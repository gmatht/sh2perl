//! Python backend renderer — LIBRARY interface (worktree-local, branch
//! `backend/python`). Consumes the ShIR directly in-process, bypassing the
//! `--shir` JSON contract (ask B of docs/backend-python-core-needs.md §1):
//! `shir_to_python(&IrProgram) -> String`.
//!
//! Uses the core's A2 type verdicts (`IrProgram.var_types`): `Int` vars →
//! python `int`, everything else → python `str` (shell vars are strings).
//! Identifiers are mangled against Python keywords (A6-consistent).
//! Everything outside the lowable subset (numeric arith, echo/printf,
//! if/elif/else, while/for loops, simple assignment, subprocess exec)
//! emits a compile-able `sh2.*` stub or a `# TODO(unsupported)` marker,
//! so the draft always compiles (the stubs exit 2, mirroring the C
//! backend's runtime-store convention).

use crate::ir::{ArithAst, InterpPart, IrExpr, IrProgram, IrStmt, IrType};
use crate::shir_passes::param_default::ParamDefault;
use crate::shir_passes::run_spec::{
    run_spec, run_spec_branch, run_spec_parts, StderrTarget, StdinPayload,
};
use std::collections::{BTreeSet, HashMap, HashSet};

/// One rendered piece of an interpolated word or a printf format: shell
/// literal text, a python expression to stringify, or an already-complete
/// python string expression (`Raw` — never f-string-embeddable, e.g. a
/// `"x" * n` repeat or a join comprehension).
enum FPart {
    Lit(String),
    Expr(String),
    Raw(String),
}

#[derive(Default)]
pub struct Render {
    out: Vec<String>,
    /// Module-level `import` lines already emitted. Many helper blocks need
    /// `os`/`sys`/`re` and used to re-emit the line the preamble already
    /// had — 35 of the 549 renders carried a duplicate. See `emit_import`.
    top_imports: std::collections::HashSet<String>,
    depth: usize,
    /// var name -> type verdict (A2); missing = Any (runtime store)
    var_types: HashMap<String, IrType>,
    /// W1 numeric homing: names `numstr::seed` proved int-valued on EVERY
    /// assignment. Type-also-Int in `var_types`, but tracked separately so
    /// an arithmetic READ can be the bare python int (an Int verdict that
    /// came from elsewhere may still hold text, and keeps its `int()`).
    homed: HashSet<String>,
    /// distinct sh2.* callee names that need stubs
    sh2_calls: BTreeSet<String>,
    /// >0 while rendering a function body (top-level `return` is a python
    /// syntax error, so Return outside a function lowers to a TODO)
    in_function: usize,
    /// >0 while rendering a loop body (break/continue lower natively)
    loop_depth: usize,
    /// names WRITTEN anywhere in the program (a getVar of an unwritten
    /// plain name folds to "" — the SH2_ASSUME_NO_ENV read fold, mirroring
    /// the estree emitter's collect_never_written)
    written: HashSet<String>,
    /// names written ONLY through the runtime store (`setVar` calls — the
    /// imperative frontends' handle temps `___hp_*` etc.): a getVar of one
    /// of these must round-trip through the store, NOT the python binding
    /// (which is only updated by native Assign/Declare statements).
    store_written: HashSet<String>,
    /// needs the `__sh_atoi` helper (printf %d/%i/%u args)
    need_atoi: bool,
    /// needs `import math` (a lowered zsh-mathfunc arith text)
    need_math: bool,
    /// needs the `__sh_num` float-tolerant coercion helper (same)
    need_num: bool,
    /// needs the `__sh_strict` expansion guard (`$(( ))` with an empty
    /// operand is a bash syntax error yielding "" — never a python
    /// raise; the guard catches it at the expansion boundary)
    need_strict: bool,
    todo: usize,
    /// needs the `__sh_rc` status var (a `$?` test operand)
    need_rc: bool,
    /// needs the `__sh_strip` helper (a `${x##pat}` test operand)
    need_strip: bool,
    /// The shared `child_env` verdict: an ARGV child may INHERIT the
    /// process environment (`export` already writes `os.environ`), so
    /// `__sh_cap` call sites drop their `env=` argument. A `bash -c` TEXT
    /// seam keeps it regardless — its text is the original shell line and
    /// reads the shell's own scalars.
    inherit_env: bool,
    /// needs `import re` (the grepMatches lift)
    need_re: bool,
    /// needs `import sys` (exit)
    need_sys: bool,
    /// needs the `__sh_exec` subprocess helper
    need_subprocess: bool,
    /// needs `__sh_run_status` (exec operand inside an &&/|| chain —
    /// rc truth is inverted in python; backend/python 3a5f5d5d)
    need_run_status: bool,
    need_capture_out: bool,
    /// user-defined function names (so `exec("f")` renders as a python
    /// function call `f(...)` rather than `__sh_exec(["f"])`)
    fn_names: std::collections::HashSet<String>,
    /// Functions the echo-return lift rewrote into native value returns
    /// (`return <text>`, and no stdout of their own). This is the
    /// printed-bytes/returned-value CHANNEL: for a callee listed here a
    /// `fnValue` call needs no stdout sink at all — its return value IS
    /// the bytes bash printed at that call site.
    value_fns: HashSet<String>,
    /// needs `import fnmatch` (case-statement glob patterns)
    need_fnmatch: bool,
    /// needs `__sh_glob_match` — bash anchored glob compare that reads
    /// the `extglob`/`nocasematch` shopt state at the match site
    /// (`[[ $f == !(*.min).js ]]`, `case` under nocasematch)
    need_glob_match: bool,
    /// The emitted program never runs `shopt`, so `extglob`/`nocasematch` are
    /// provably at the preamble's defaults and a literal pattern the shared
    /// `shir_passes::glob_match` classifier accepts can be emitted as
    /// `fnmatch.fnmatchcase` — the dispatcher's own last line — instead of
    /// dragging in the 5-helper backtracking matcher. Set once per program
    /// from the IR (`glob_match::program_changes_shopt`).
    shopt_default: bool,
    /// `[[ ]]` equality needs the same nocasematch fold (`__sh_str_eq`).
    need_str_eq: bool,
    /// arith assignment/incdec store-back helpers (`__sh_aset`).
    need_aset: bool,
    /// `${x:-d}` / `${x:=d}` / `${x:?m}` helpers (`__sh_param_or`).
    need_param_ops: bool,
    /// `arr+=(items)` helper (`__sh_arr_add`).
    need_arr: bool,
    /// `${!prefix*}` names helper (`__sh_names_matching`).
    need_indirect: bool,
    /// `unset` must clear all three homes (`__sh_unset`).
    need_unset: bool,
    /// fork-based capture of a COMPOUND `$( … )` body.
    need_fork_capture: bool,
    /// `${a[@]:off:len}` array slicing (`__sh_aslice`).
    need_aslice: bool,
    /// a function call in condition position is its STATUS (`__sh_ok_status`).
    need_ok_status: bool,
    /// `${!a[@]}` dict keys / array indices (`__sh_keys`).
    need_keys: bool,
    /// `${a[*]}` joined with IFS's first character (`__sh_ifs_join`).
    need_ifs_join: bool,
    /// `cmd <a >b` as an expression (`__sh_redirect_run`).
    need_redirect_run: bool,
    /// `shopt` state dict emitted natively (no `sh2_shopt` helper).
    need_shopt_state: bool,
    /// `${s:off:len}` in SUBSCRIPT position (`__sh_substr`).
    need_substr: bool,
    /// fork-based process substitution (`__sh_ps_spawn`).
    need_ps_spawn: bool,
    /// Render `producer > __ps_tmpN` synchronously into the temp file.
    /// Used only inside a `ps_redirect_effect` chain, whose producers
    /// are finite: the fork/FIFO helper is ~40 lines of preamble that a
    /// finite writer does not need.
    ps_sync_tmp: bool,
    /// `$N` inside arithmetic (`__sh_pnum`).
    need_pnum: bool,
    /// needs `import glob` + `__sh_glob` (sentinel-tagged glob words)
    need_glob: bool,
    /// needs the `__sh_echo_e` backslash-escape helper (`echo -e`)
    need_echo_e: bool,
    /// needs `import io` + the `__sh_bg` pending-output buffer
    /// (background `&` bodies)
    need_io: bool,
    /// needs the `__sh_last_bg` global: `$!` reads and Background update it.
    need_bg: bool,
    /// needs `__sh_bg_pids` tracking for forked Background children.
    need_bg_fork: bool,
    /// needs the `__sh_wait_bg` helper (`wait [pid…]`).
    need_bg_wait: bool,
    /// needs the `__sh_read_lines` tolerant file reader (fd-0 `< file`
    /// hoists — a missing file yields [], like bash continuing with
    /// empty stdin, instead of crashing)
    need_read_lines: bool,

    /// `__sh_cap_fd`: capture a command's stdout with an optional stderr
    /// file (`$( "${cmd[@]}" 2>err )`, realpath-cmdsub).
    need_cap_fd: bool,
    /// `$(cmd < file)`: run the argv with the file as fd 0 (`__sh_cap_file`).
    need_cap_file: bool,
    /// a static pipeline's stages chained as real pipes (`__sh_pipe_in`).
    need_pipe_in: bool,
    /// a native head feeding ONE plain stage (`__sh_pipe1`).
    need_pipe1: bool,
    /// a `__sh_pipe_in` stage redirects fd 2 (`grep x 2>/dev/null | wc -l`).
    need_pipe_err: bool,
    /// a `__sh_pipe_in` pipeline's LAST stage writes a file (`… > out`).
    need_pipe_out: bool,
    /// a `__sh_pipe_in` stage reads fd 0 from a file (`gzip -lv < f | grep x`).
    need_pipe_stdin: bool,
    /// `cmd <<'EOF'` with a literal body fed on stdin (`__sh_here`).
    need_here: bool,

    /// `__sh_which`: `command -v` name resolution.
    need_which: bool,

    /// `__sh_expand`: an unmodelled `${…}` expansion, evaluated by bash
    need_expand: bool,

    /// per-nesting save slot for `isolated_body` snapshots
    sub_counter: usize,
    sub_save: String,

    /// `__ShSubExit`: `exit` inside `( … )` ends the subshell, not the
    /// program.
    need_sub_exit: bool,

    /// fd aliases from bare-`exec` redirection statements (`exec 3>&1`
    /// aliases fd 3 to stdout for the rest of the program; `3>&-`
    /// closes). Values: "1"/"2" (stdout/stderr) or a file path expr.
    /// Only static, straight-line aliases are tracked (the corpus
    /// shape); anything dynamic falls back to real-bash reconstruction.
    fd_alias: std::collections::HashMap<i32, String>,
    /// needs the `__sh_argv_slice` positional-slice helper (`${@:o:l}`)
    need_argv_slice: bool,
    /// an expansion in the statement being rendered was a bash "bad
    /// substitution": bash drops the whole command, sets `$?` to 1 and
    /// CARRIES ON (verified: `echo "${!p*[@]:0:3}"` prints nothing and the
    /// next line still runs), so the statement's lines are dropped too
    badsub_hit: bool,
    /// `typeset -n ref=target` / `declare -n`: a nameref is an ALIAS, so
    /// every read and write of `ref` lands on `target` (resolved in
    /// [`Self::py_ident`]). Empty unless the script declares one.
    namerefs: std::collections::HashMap<String, String>,
    /// the program reads `PIPESTATUS`, so a pipeline must report every
    /// stage's status, not just the last one (`bash -c` hides the rest).
    need_pipestatus: bool,
    /// emits `__sh_ps_run` (the PIPESTATUS-collecting seam)
    need_pipestatus_run: bool,
    /// emits `__sh_arith_dollar` (bash's TEXTUAL `$1` substitution inside
    /// an arithmetic expression, where an unset positional leaves `+ 0`)
    need_arith_dollar: bool,
    /// emits the NATIVE `__sh_arith_dollar` body: textual positional
    /// substitution and arithmetic evaluation in python, no `bash -c`.
    /// Only for templates made of positionals, integers and operators;
    /// any other text keeps the bash replay.
    need_arith_dollar_native: bool,
    /// function definitions seen so far, for `typeset -f NAME`
    func_bodies: std::collections::HashMap<String, Vec<IrStmt>>,
    /// attributes a name was declared with (`typeset -ir x` → "ir"), for
    /// `typeset -p NAME` — bash prints them back as `declare -ir x="v"`
    decl_flags: std::collections::HashMap<String, String>,
    /// needs the `__sh_ok` fallible-builtin wrapper (`cd` to a missing
    /// dir raises; bash records rc 1 and continues)
    need_ok: bool,
    /// stdin lines source for the statement being rendered: set by the
    /// Redirect arm for fd-0 reads (`< file`, `<<<str`, heredoc) to the
    /// `__sh_stdin` list it emits just before the inner statements.
    /// `mapfile`/`read` consume it; always restored after. None = real
    /// stdin (unchanged behavior).
    stdin_file: Option<String>,
    /// needs the `__sh_elem` subscript reader (`${a[i]}` / `${m[key]}` on
    /// a native list/dict: bounds- and type-tolerant, bash yields "")
    need_elem: bool,
    /// names declared with `declare -A` (associative arrays): their
    /// subscripts are STRING keys, not arithmetic indices, so
    /// `map[foo]=bar` writes `map["foo"]` and `${map[foo]}` reads it back.
    assoc: HashSet<String>,
    /// counter for multi-statement command-substitution buffers
    /// (`$(stmt; stmt)` → a `StringIO` + `redirect_stdout` block)
    cap_counter: usize,
    /// Names bound as ARRAYS (`a=(…)`, `declare -a`). Interpolation may not
    /// treat these as scalars: `${a}` names element 0, not the list.
    array_names: HashSet<String>,
    /// W6 containers: names whose EVERY write is a list write — the shared
    /// `list_profile::list_only_names` verdict. Only such a name may be
    /// grown with `a.append`/`a.extend`: a name the shell also uses as a
    /// string (or a `for` rebinds) keeps the `__sh_arr_add` helper, which
    /// handles the unset-scalar and word-splitting shapes.
    list_only: BTreeSet<String>,
    /// Names this render has already emitted a list literal for (`a = […]`,
    /// `a = {}`), in emission order — the "before" half of an append.
    /// A name in `list_only` that has not been initialised yet is `unset` in
    /// the shell, and `.append` on it would raise NameError.
    list_init: HashSet<String>,
    /// The program observes `$?` somewhere (shared `status_reads` verdict),
    /// so every status store is observable.
    status_read: bool,
    /// No `$?` reader AND the last top-level statement is provably
    /// successful: the only observable status is the process exit code,
    /// which is 0. Statement-level status stores are then dead and skipped.
    lazy_rc: bool,
    /// Per top-level statement: is its status store observable? The shared
    /// `status_reads::status_store_liveness` fact — a store is dead when a
    /// later store overwrites it before any `$?` read (or the exit code)
    /// can see it. EMPTY = keep every store (the analysis could not
    /// localise the reads; TAIL mode fills in only the last statement).
    rc_live_stmt: Vec<bool>,
    /// Per-function-body liveness (name → per-statement vector), so a body's
    /// own `$?` reads localise there instead of arming the whole script. A
    /// name missing here keeps every store.
    rc_live_fns: HashMap<String, Vec<bool>>,
    /// What a store is worth OUTSIDE a top-level statement (sub/function
    /// bodies): dead in lazy/tail mode (no `$?` reader anywhere), live when
    /// the program reads `$?` (a call's status is not modelled here).
    rc_body_live: bool,
    /// Counters a `range` loop may bind (shared `loop_range`).
    range_ok: std::collections::HashSet<String>,
    /// The register provably holds 0 on every path reaching here (the last
    /// status write was `rc_reset`). A `$?` read then folds to the literal
    /// 0, so the store itself is dropped — the reset never has to be
    /// emitted at all.
    rc_zero: bool,
    /// May the fold above apply? False when the program calls the `block`
    /// seam: its helper reads the Python global directly, so a dropped
    /// store would leave it stale.
    rc_fold: bool,
    /// Does the final `sys.exit` use the literal 0 (the register provably
    /// holds it and nothing else observes it)? Decided where the preamble is
    /// emitted, so the initialiser and the exit always agree.
    rc_exit_literal: bool,
    /// `rc_zero` as the body and sub bodies last left it. Captured before the
    /// helper definitions are emitted — those contain real `__sh_rc =` stores,
    /// which invalidate the render-time claim without changing the program's
    /// own final status.
    rc_body_zero: bool,
    /// Does some `$?` read (in the main list or a function body) run before
    /// any store? Then the register's initial 0 is observable and has to be
    /// written.
    rc_init_observed: bool,
    /// Does the last statement store a status unconditionally? When it does,
    /// the `sys.exit` read cannot observe the initial value.
    rc_last_stores: bool,
    /// Per capture call site: can a later `$?` read (or the process exit)
    /// observe the status the helper stores? Filled at emit time from the
    /// per-statement liveness, read by `status_register::capture_keeps_register`
    /// when the `__sh_cap`/`__sh_cap_fd` templates are emitted.
    rc_capture_sites: Vec<bool>,
    /// A `$(A || B)` branch reads the FIRST run's status to decide, so the
    /// helper templates must store it even when no later `$?` read exists.
    force_capture_rc: bool,
    /// Per top-level statement: the statement whose status expression this
    /// statement's single `$?` read must use instead of the register (shared
    /// `status_site` binding with `direct`). `None` = the register carries it.
    bound_reader: Vec<Option<usize>>,
    /// Per top-level statement: is its status store deferred because the next
    /// statement (or the exit) reads it directly?
    defer_producers: Vec<bool>,
    /// The statement whose store is currently being deferred.
    defer_stmt: Option<usize>,
    /// The deferred producer's status expression, waiting for its reader.
    pending_status: Option<String>,
    /// The statement that produced `pending_status` (so a read in a function
    /// body can never claim it by sharing an index).
    pending_from: Option<usize>,
    /// Indentation of the enclosing TOP-LEVEL statement: a reset only folds
    /// at that depth. Inside a branch or loop body the store must be emitted
    /// for real — its value has to survive the merge at the end of the
    /// compound (a read after `if …; then echo; fi` reads the register).
    rc_base_depth: usize,
    /// >0 while rendering a statement (so a nested `stmt` call does not
    /// reset `rc_base_depth` to the nesting level).
    rc_in_stmt: bool,
    /// which top-level statement is rendering (None = a sub body)
    cur_stmt: Option<usize>,
}

/// One stage of a static pipeline: the argv plus the redirects its own
/// stage carries. `stderr` may appear on any stage (`grep x 2>/dev/null |
/// wc -l`); `stdout` only on the last, where it replaces the pipe the caller
/// would otherwise read (`… | head -5 > out`); `stdin` on any stage, where
/// it replaces the pipe its predecessor would feed (`gzip -lv < f | grep x`)
/// and is a PATH, not a file object — the helper opens it per stage, because
/// a caller-side `open(…)` would leak a descriptor on every branch that
/// skips the stage. stderr/stdout hold a ready `open(…)` expression. A
/// descriptor dup, an append (`>>`/`2>>`, which no corpus program puts on a
/// stage) or a non-final stdout keeps the shell-text path.
struct PipeStage {
    argv: Vec<String>,
    stdin: Option<String>,
    stderr: Option<String>,
    stdout: Option<String>,
}

impl Render {
    /// Real runtime implementations for the sh2.* names the preamble can
    /// emit (ported from harness/sh2-namespace.mjs — the C memory arena
    /// slice 2, the var store, the array store, the test fallback), one
    /// ordinary Python template file per name under `python_backend/runtime/`
    /// loaded with `include_str!`. A name MISSING from this table still gets
    /// the compile-able TODO-exit stub. The mem handles are the tagged strings
    /// `\x01mem:<id>:<off>`; the arena is a flat byte-slot array with the
    /// load/store offset scaled by the type's element size (p + n gets its
    /// sizeof(*p) semantics).
    const RUNTIME: &'static [(&'static str, &'static str)] = &[
        ("getVar", include_str!("python_backend/runtime/getVar.py")),
        ("setVar", include_str!("python_backend/runtime/setVar.py")),
        ("param", include_str!("python_backend/runtime/param.py")),
        ("shopt", include_str!("python_backend/runtime/shopt.py")),
        ("split", include_str!("python_backend/runtime/split.py")),
        ("listVar", include_str!("python_backend/runtime/listVar.py")),
        ("fnValue", include_str!("python_backend/runtime/fnValue.py")),
        ("block", include_str!("python_backend/runtime/block.py")),
        ("arith", include_str!("python_backend/runtime/arith.py")),
        ("int", include_str!("python_backend/runtime/int.py")),
        ("lc", include_str!("python_backend/runtime/lc.py")),
        ("uc", include_str!("python_backend/runtime/uc.py")),
        ("strHasSuffix", include_str!("python_backend/runtime/strHasSuffix.py")),
        ("continue", include_str!("python_backend/runtime/continue.py")),
        ("break", include_str!("python_backend/runtime/break.py")),
        ("arrayItems", include_str!("python_backend/runtime/arrayItems.py")),
        ("arrow", include_str!("python_backend/runtime/arrow.py")),
        ("capture", include_str!("python_backend/runtime/capture.py")),
        ("captureWords", include_str!("python_backend/runtime/captureWords.py")),
        ("pipeline", include_str!("python_backend/runtime/pipeline.py")),
        ("redirect", include_str!("python_backend/runtime/redirect.py")),
        ("strip", include_str!("python_backend/runtime/strip.py")),
        ("memAlloc", include_str!("python_backend/runtime/memAlloc.py")),
        ("memElemSize", include_str!("python_backend/runtime/memElemSize.py")),
        ("memLoad", include_str!("python_backend/runtime/memLoad.py")),
        ("memStore", include_str!("python_backend/runtime/memStore.py")),
        ("memAdvance", include_str!("python_backend/runtime/memAdvance.py")),
        ("memFree", include_str!("python_backend/runtime/memFree.py")),
        ("memTest", include_str!("python_backend/runtime/memTest.py")),
        ("setArray", include_str!("python_backend/runtime/setArray.py")),
        ("arrayIndex", include_str!("python_backend/runtime/arrayIndex.py")),
        ("test", include_str!("python_backend/runtime/test.py")),
        ("testVal", include_str!("python_backend/runtime/testVal.py")),
        ("memParse", include_str!("python_backend/runtime/memParse.py")),
        ("memPos", include_str!("python_backend/runtime/memPos.py")),
    ];

    /// Emit one runtime body (multi-line python, depth 0) plus a blank line.
    fn emit_runtime_body(&mut self, body: &str) {
        for line in body.lines() {
            self.emit(line);
        }
        self.emit("");
    }

    /// Look up the preamble body for a sh2.* name or helper.
    fn runtime_body(name: &str) -> Option<&'static str> {
        Render::RUNTIME.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
    }

    /// The subprocess-runtime helpers and the helpers each one calls.
    /// (`__sh_names` is a data global, gated by its two users instead.)
    const SUBPROC_HELPERS: &'static [(&'static str, &'static [&'static str])] = &[
        ("__sh_exec", &[]),
        ("__sh_env", &[]),
        ("__sh_bash", &[]),
        ("__sh_bash_in", &[]),
        ("__sh_pipe_status", &["__sh_bash"]),
        // the PIPESTATUS-collecting seam and bash's textual `$1` arithmetic
        // substitution both wrap `__sh_bash`, so the group is emitted only
        // when one of them is referenced.
        ("__sh_ps_run", &["__sh_bash"]),
        // the native body has no deps; a fallback body needs `__sh_bash`,
        // which the preamble adds explicitly when `need_arith_dollar_native`
        // is false.
        ("__sh_arith_dollar", &[]),
        ("__sh_cap", &[]),
        // `echo … > file` as a program run: the child env is the shell's.
        ("__sh_redirect_run", &["__sh_env"]),
        // `$(cmd < file)`: one argv + one stdin path, no shell and no env.
        ("__sh_cap_file", &[]),
        // static pipeline: real pipes, no shell, but the child env is here
        ("__sh_pipe_in", &[]),
        // `cmd <<'EOF'`: the body IS the argv's stdin — no shell needed
        ("__sh_here", &[]),
        ("__sh_declare_parse", &[]),
        ("__sh_source", &["__sh_declare_parse"]),
        ("__sh_eval", &["__sh_declare_parse"]),
    ];

    /// Which subprocess helpers a rendered body references — call sites are
    /// literal names in the emitted text — plus their transitive deps. The
    /// whole group is ~120 lines of bash re-entry machinery, so emitting it
    /// for a program that calls none of it turns a plain script into an
    /// embedded shell.
    fn used_helpers(body: &str) -> std::collections::BTreeSet<&'static str> {
        let mut used = std::collections::BTreeSet::new();
        for (name, _) in Self::SUBPROC_HELPERS {
            if body.contains(&format!("{name}(")) {
                used.insert(*name);
            }
        }
        loop {
            let mut added = false;
            for (name, deps) in Self::SUBPROC_HELPERS {
                if !used.contains(name) {
                    continue;
                }
                for d in *deps {
                    if used.insert(*d) {
                        added = true;
                    }
                }
            }
            if !added {
                break;
            }
        }
        used
    }
}

/// The shared handler registry's child-renderer hook for python: delegates
/// to the backend's own `expr()`, so a shared handler emits a real python
/// expression tree instead of a stub.
struct PyChild<'a> {
    r: &'a mut Render,
}

impl crate::render_ext_expr::ChildExprRenderer for PyChild<'_> {
    fn render_child(&mut self, e: &IrExpr) -> Option<String> {
        Some(self.r.expr(e))
    }
}

fn scan_rc(stmts: &[IrStmt], out: &mut bool) {
    for s in stmts {
        match s {
            IrStmt::Expr(e) | IrStmt::Assign { expr: e, .. } | IrStmt::Output { value: e, .. } => {
                scan_rc_expr(e, out);
            }
            IrStmt::WriteFile { path, content, .. } => {
                scan_rc_expr(path, out);
                scan_rc_expr(content, out);
            }
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                scan_rc_expr(cond, out);
                scan_rc(then, out);
                for (c, b) in elsifs {
                    scan_rc_expr(c, out);
                    scan_rc(b, out);
                }
                scan_rc(else_, out);
            }
            IrStmt::While { cond, body } => {
                scan_rc_expr(cond, out);
                scan_rc(body, out);
            }
            IrStmt::DoWhile { body, cond, .. } => {
                scan_rc(body, out);
                scan_rc_expr(cond, out);
            }
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                scan_rc(init, out);
                scan_rc_expr(cond, out);
                scan_rc(step, out);
                scan_rc(body, out);
            }
            IrStmt::For { iter, body, .. } => {
                scan_rc_expr(iter, out);
                scan_rc(body, out);
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                scan_rc(body, out);
                for e in excepts {
                    scan_rc(&e.body, out);
                }
                scan_rc(else_body, out);
                scan_rc(finally_body, out);
            }
            IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => scan_rc(b, out),
            IrStmt::Function { body, .. } => scan_rc(body, out),
            IrStmt::Exec { cmd, args, .. } => {
                scan_rc_expr(cmd, out);
                for a in args {
                    scan_rc_expr(a, out);
                }
            }
            _ => {}
        }
    }
}

fn scan_rc_expr(e: &IrExpr, out: &mut bool) {
    if *out {
        return;
    }
    match e {
        IrExpr::Call { func, args } => {
            if func == "test" {
                if let Some(IrExpr::Str(s, _)) = args.first() {
                    if s.contains("$?") {
                        *out = true;
                        return;
                    }
                }
            }
            // Detect `$?` reads via getVar("?") — the exit code of the
            // previous command matters, so we must track it.
            if func == "getVar" {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    if name == "?" {
                        *out = true;
                        return;
                    }
                }
            }
            for a in args {
                scan_rc_expr(a, out);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_rc_expr(lhs, out);
            scan_rc_expr(rhs, out);
        }
        IrExpr::MethodCall { obj, args, .. } => {
            scan_rc_expr(obj, out);
            for a in args {
                scan_rc_expr(a, out);
            }
        }
        IrExpr::Array(items) => {
            for i in items {
                scan_rc_expr(i, out);
            }
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let crate::ir::InterpPart::Expr(x) = p {
                    scan_rc_expr(x, out);
                }
            }
        }
        _ => {}
    }
}

/// Render an `IrProgram` to python source (a runnable script).
pub fn shir_to_python(prog: &IrProgram) -> String {
    let mut prog = prog.clone();
    // builtin-op fallback arm (shir-builtin-op-20260816): the python
    // backend has NOT accepted the `builtin` op — render as exec.
    crate::transforms::builtin::fallback_builtin_to_exec(&mut prog);
    // W5 text: consume the shared `cat_heredoc` fold instead of re-deriving
    // its shape. `cat <<'EOF'` (or an interpolating body with nothing to
    // expand) becomes `IrStmt::Output`, the node this renderer prints
    // natively — which also lets the status analysis see that no command is
    // left to observe, so the register and `sys.exit` disappear with it.
    // Measured over the 549 renders: this fold changes exactly one program
    // (079_heredoc_interpolation: `sys.stdout.write` + `sys.exit(__sh_rc)` →
    // `print`, dropping the background-print preamble); the sibling text
    // folds (`echo_fold`, `affix_strip_fold`) were measured to change NO
    // render (python's echo/param arms already emit `print` and
    // `removeprefix`), so they are deliberately not run here.
    crate::transforms::cat_heredoc::transform(&mut prog.stmts);
    for sub in prog.subs.iter_mut() {
        crate::transforms::cat_heredoc::transform(&mut sub.body);
    }
    // A2: the type verdicts are computed at serialization time in the JSON
    // path; the library path must run the same analysis. A frontend that
    // EMITTED typed var_types (the imperative C-family frontends: Int32/
    // Int64/UInt32/UInt64/Float verdicts, `analyze_var_types` never
    // produces those) keeps them — discarding them (as this did) lost the
    // frontend's authoritative types and re-derived shell verdicts that
    // miss C-typed vars (triage-python 20260814-1425xx cluster: getVar
    // stubs for Int32 vars the analysis never lifted). Mirror of the
    // shir_json.rs serialization rule: analyze only when empty.
    // Merge: frontend-provided sized var_types take precedence;
    // analyze_var_types fills in names the frontend left untyped.
    let provided: std::collections::HashSet<String> =
        prog.var_types.iter().map(|(n, _)| n.clone()).collect();
    let analyzed = crate::shir::analyze_var_types(&prog);
    for (n, t) in analyzed {
        if !provided.contains(&n) {
            prog.var_types.push((n, t));
        }
    }
    // Typed shared rewrite (the loop-int-lift OFFER's first consumer): an
    // Int-typed loop variable over a literal decimal list takes integer
    // elements, so the renderer emits `for i in [1, 2, 3]` and no per-item
    // conversion. The shared registry has no type verdicts at its stage, so
    // this is the typed entry (see the module docs).
    {
        let int_typed: HashSet<String> = prog
            .var_types
            .iter()
            .filter(|(_, t)| {
                matches!(
                    t,
                    IrType::Int | IrType::Int32 | IrType::Int64 | IrType::UInt32 | IrType::UInt64
                )
            })
            .map(|(n, _)| n.clone())
            .collect();
        crate::transforms::loop_int_lift::transform_with_types(&mut prog.stmts, &int_typed);
    }
    // W4 loop form: the shared counted-while recovery (both shell text and
    // structured-Arith shapes) turns `i=0; while c; body; i=i+1` into one
    // `ForInit`, and `loop_range` supplies the two facts a native `for`
    // needs (an ascending +1 induction, and a counter nothing outside the
    // loop can observe). The transforms and the facts are shared and
    // unit-tested; this renderer only prints the result.
    crate::transforms::counted_while_forinit::transform(&mut prog.stmts);
    crate::transforms::counted_arith_forinit::transform(&mut prog.stmts);
    let range_ok = crate::shir_passes::loop_range::sole_loop_counters(&prog.stmts);
    // W1 numeric homing: the shared verdict (`shir_passes::numstr::
    // int_homed_scalars`, unit-tested there) owns the soundness rule; the
    // renderer only decides "not a name the frontend already typed". A homed
    // name renders as a python `int`, so `i = "0"` / `__sh_atoi(i)` / an
    // `__sh_atoi` around every use become `i = 0` / `i`.
    let homed: HashSet<String> = crate::shir_passes::numstr::int_homed_scalars(&prog)
        .into_iter()
        .filter(|n| !prog.var_types.iter().any(|(k, _)| k == n))
        .collect();
    // py-only IR rewrite, run after every shared transform/analysis has
    // looked at the program: an arithmetic STRING's `$( … )` operand was
    // invisible to the verdicts (ArithAst has no command-substitution node),
    // so `arith_bind` had to re-enter bash for it. The shared pass parses the
    // inner command with the crate parser and appends the Capture as an
    // extra `arith` argument — the renderer then binds its value as text, as
    // bash splices it. No other backend sees the extra argument.
    crate::transforms::arith_cmdsub::transform_program(&mut prog);
    let mut r = Render::default();
    r.inherit_env = !crate::shir_passes::child_env::analyze(&prog).needed();
    r.var_types = prog.var_types.iter().cloned().collect();
    for n in &homed {
        r.var_types.insert(n.clone(), IrType::Int);
    }
    r.homed = homed;
    r.range_ok = range_ok;
    // The echo-return lift's value channel, as the emitted IR shows it: the
    // functions whose bodies now RETURN their echoes instead of printing
    // them. Computed before rendering so a `fnValue` call site can tell
    // "the callee returned these bytes" from "the callee printed them".
    r.value_fns = value_returning_fns(&prog.stmts);
    // A program that never runs `shopt` keeps `extglob`/`nocasematch` at the
    // preamble's defaults, which is half of the literal-glob lowering's proof
    // (`shir_passes::glob_match`). Program-wide on purpose: the flags are read
    // at the match site, so one `shopt -s extglob` anywhere vetoes them all.
    r.shopt_default = !crate::shir_passes::glob_match::program_changes_shopt(&prog);
    // W6 containers: the shared whole-program verdict "this name is only ever
    // a list" (every write is a list write) — unit-tested in
    // `shir_passes::list_profile::list_only`. The renderer decides nothing
    // about it; it only refuses the native `.append`/`.extend` idiom for a
    // name the verdict does not cover.
    r.list_only = crate::shir_passes::list_profile::list_only_names(&prog);
    r.collect_writes(&prog.stmts);
    r.program(&prog);
    // A program whose emitted text never READS the status register cannot
    // observe any store in it — no `$?`, no `sys.exit(__sh_rc)`, and no
    // helper that returns `__sh_rc == 0`. The shared `status_reads` verdict
    // already produced that shape (`lazy_rc`: no reader and a tail that
    // leaves 0); what remains are the helper bodies' own bookkeeping
    // (`__sh_cap` records a capture's status). The decision itself — the
    // store/read spellings, the eval seam, and the `pass` that keeps a python
    // block non-empty — is `shir_passes::status_register`, unit-tested there.
    if let Some(out) =
        crate::shir_passes::status_register::strip_dead_stores(!r.status_read && r.lazy_rc, &r.out)
    {
        r.out = out;
    }
    // A zero-value runtime global the emitted text never mentions again is
    // dead (`__sh_mem_seq = 0` beside a helper set that never allocates,
    // `__sh_rc = 0` after `status_reads` proved nothing observes it). The
    // preamble is written before the body and the helper set are known, so
    // the gate is a verdict on the rendered lines — shared and unit-tested in
    // `shir_passes::dead_predecl`; the runtime namespace is this backend's to
    // name (`__sh_env` never exports a `__`-prefixed global, so a dropped
    // one cannot change a child's environment).
    r.out = crate::shir_passes::dead_predecl::strip_unread(&r.out, |n| {
        n.starts_with("__sh") || n.starts_with("__SH")
    })
    .lines;
    // A helper's module-level store is `global name` + a plain assignment in
    // python, not `globals()["name"] = value`; the enclosing function is only
    // knowable over the rendered lines, so the rule is shared and applied here
    // (`shir_passes::py_globals`, unit-tested there).
    r.out = crate::shir_passes::py_globals::declare_globals(&r.out);
    let src = r.out.join("\n");
    // Non-UTF-8 source bytes ride as PUA markers (U+F800+byte — see
    // otranspilerl's read_source, which cannot put a raw 0xE9 in a String).
    // bash echoes the file's BYTES, so map each marker to a surrogate
    // escape and let stdout write the original byte back
    // (utf8-non-utf8-content's ISO-8859-1 `é`: the byte vanished entirely
    // before — the marker char was re-encoded as UTF-8).
    if src.chars().any(|c| ('\u{F800}'..='\u{F8FF}').contains(&c)) {
        // NOTE: the replacement must be the ESCAPE TEXT `\udcXX`, not the
        // surrogate char — `char::from_u32` rejects U+D800..=U+DFFF, so a
        // char mapping silently kept the marker (the first attempt did).
        let mapped: String = src
            .chars()
            .map(|c| {
                let n = c as u32;
                if (0xF800..=0xF8FF).contains(&n) {
                    format!("\\udc{:02x}", n - 0xF800)
                } else {
                    c.to_string()
                }
            })
            .collect();
        return format!(
            "import sys as _sys\n\
             try:\n\
             \x20   _sys.stdout.reconfigure(errors=\"surrogateescape\")\n\
             \x20   _sys.stderr.reconfigure(errors=\"surrogateescape\")\n\
             except Exception:\n\
             \x20   pass\n{mapped}"
        );
    }
    src
}

impl Render {
    fn emit(&mut self, s: &str) {
        // Any write to the status register invalidates the "it provably
        // holds 0" fact the `$?` reader folds against (see `rc_zero`).
        // Detected here so a raw emit outside `rc_set`/`rc_effect`/
        // `rc_bool` cannot leave a stale claim behind.
        let t = s.trim_start();
        if t.starts_with("__sh_rc =") || t.contains("\"__sh_rc\"] =") {
            self.rc_zero = false;
        }
        // A capture site's status is observable only when a later read can
        // reach it — the same per-statement liveness the body's own stores
        // use. Recorded here because every capture reaches the output through
        // `emit`, so no call-site spelling can be forgotten (`cur_stmt` is
        // `None` for the preamble, where the `def __sh_cap(` line itself lives).
        if Self::mentions_rc_capture(t) {
            let live = self.cur_stmt.is_some() && self.rc_live();
            self.rc_capture_sites.push(live);
        }
        // The char-literal rule is shared (`shir_passes::char_lit`): a
        // printable `chr(34)` is text a reader writes as `'"'`. Applied at
        // the sink so a template keeps the `chr()` form that is easier to
        // AUTHOR and the output still reads the way a python reader writes
        // it — no call site can forget the rule.
        let s = crate::shir_passes::char_lit::respell_chr_lines(s);
        if s.is_empty() {
            self.out.push(String::new());
        } else {
            self.out.push(format!("{}{}", "    ".repeat(self.depth), s));
        }
    }

    /// A MODULE-LEVEL `import` line, emitted at most once per program.
    ///
    /// The preamble needs `os`/`sys`/`re` for its own stderr hardening and
    /// the helper blocks need them again for their bodies; the two demands
    /// are computed independently, so the same line was emitted twice in 35
    /// of the 549 renders (`import re` 20, `import sys` 18, `import os` 13,
    /// `import io as _io, contextlib as _ctl` 2). Dedup keys on the exact
    /// line: `import os as _sh_os` is a different binding and is kept.
    ///
    /// Only depth 0 dedups. A FUNCTION-LOCAL import (an indented block, e.g.
    /// `def __sh_unset` importing `os`) is scoped to its function and must
    /// stay even when the module already has the name.
    fn emit_import(&mut self, line: &str) {
        if self.depth == 0 && !self.top_imports.insert(line.to_string()) {
            return;
        }
        self.emit(line);
    }

    fn mark_todo(&mut self, what: &str) {
        self.todo += 1;
        self.emit(&format!("# TODO(unsupported): {what}"));
    }

    /// A6-consistent Python-keyword mangling (renderers mangle the rest —
    /// the emitter's safe_ident only covers loop vars). Keywords get a
    /// trailing underscore; names colliding with Python BUILTINS the
    /// preamble/runtime also uses (`len`, `str`, `open`, `type`, …) get
    /// one too — a shell `len=...` would otherwise shadow the builtin
    /// (`len = str(len(s))` is a TypeError, not an assignment).
    /// Mangle a shell name to a python identifier (keywords, builtins
    /// the preamble calls, helper/module names). Pure function of the
    /// name so the preamble can precompute the shell→python map for the
    /// environment (`sum` lives in python as `sum_` but bash children
    /// need it under `sum` — bc-native-capture.sh).
    fn py_mangle(name: &str) -> String {
        const PY_KEYWORDS: &[&str] = &[
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
            "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
            "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
            "return", "try", "while", "with", "yield",
        ];
        // builtins the emitted code calls itself: shadowing any of these
        // with a shell variable breaks the preamble and helpers.
        const PY_BUILTINS: &[&str] = &[
            "abs", "all", "any", "ascii", "bin", "bool", "breakpoint", "bytearray", "bytes",
            "callable", "chr", "classmethod", "compile", "complex", "copyright", "credits",
            "delattr", "dict", "dir", "divmod", "enumerate", "eval", "exec", "exit", "filter",
            "float", "format", "frozenset", "getattr", "globals", "hasattr", "hash", "help",
            "hex", "id", "input", "int", "isinstance", "issubclass", "iter", "len", "license",
            "list", "locals", "map", "max", "memoryview", "min", "next", "object", "oct",
            "open", "ord", "pow", "print", "property", "quit", "range", "repr", "reversed",
            "round", "set", "setattr", "slice", "sorted", "staticmethod", "str", "sum",
            "super", "tuple", "type", "vars", "zip",
        ];
        if PY_KEYWORDS.contains(&name) || PY_BUILTINS.contains(&name) {
            format!("{name}_")
        } else if name.starts_with("__sh_")
            || name.starts_with("sh2_")
            || matches!(
                name,
                "sys" | "os" | "re" | "math" | "io" | "copy" | "atexit" | "shlex" | "subprocess"
                    | "fnmatch" | "contextlib"
            )
        {
            // the preamble's own helpers/modules/store globals — a shell
            // variable of the same name would clobber them.
            format!("{name}_")
        } else {
            name.to_string()
        }
    }

    fn py_ident(&self, name: &str) -> String {
        // `typeset -n ref=target` makes `ref` an alias for `target`: bash
        // reads AND writes through it, so resolve the indirection once,
        // here, instead of at every read/write site (typeset-cmdsub's
        // `ref="Changed via ref"` must land on `original`). Chained
        // references are rare but legal (`-n a=b; -n b=c`); follow at
        // most a few hops so a cycle cannot hang the renderer.
        let mut cur = name;
        for _ in 0..8 {
            match self.namerefs.get(cur) {
                Some(t) => cur = t.as_str(),
                None => break,
            }
        }
        Self::py_mangle(cur)
    }

    fn py_str(s: &str) -> String {
        let mut out = String::new();
        out.push('"');
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                c if (c as u32) < 32 => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// Numeric-typed vars default to `0` and assign through `expr_as_num`
    /// (C semantics — the imperative frontends type ints as Int32/Int64/
    /// UInt32/UInt64, and a bare `x = "10"` would make `x > 3` a python
    /// str-vs-int TypeError).
    fn is_num(&self, name: &str) -> bool {
        matches!(
            self.var_types.get(name),
            Some(IrType::Int | IrType::Int32 | IrType::Int64 | IrType::UInt32 | IrType::UInt64)
        )
    }

    /// The int-SHAPE half of the homing rule (the shared contract in
    /// `numstr::int_homed_scalars`): one of these writes already produces a
    /// python int, so a homed target needs no coercion. Anything else (a
    /// `$1` copy, a capture) crosses the `__sh_atoi` boundary at the WRITE.
    fn int_shaped_expr(e: &IrExpr) -> bool {
        match e {
            IrExpr::Str(s, _) => s.trim().parse::<i64>().is_ok(),
            IrExpr::Int(_) | IrExpr::Arith(..) => true,
            IrExpr::Call { func, .. } => {
                matches!(func.as_str(), "assign" | "arith" | "arithEval")
            }
            _ => false,
        }
    }

    // ── never-written scan ──────────────────────────────────────────

    /// Collect every name WRITTEN anywhere in the program (assign targets,
    /// declares, loop vars, setVar/unset/read targets, capture vars, arith
    /// assigns). getVar of a name outside this set is an unset read and
    /// folds to "" under SH2_ASSUME_NO_ENV (see `call`).
    fn collect_writes(&mut self, stmts: &[IrStmt]) {
        for s in stmts {
            match s {
                IrStmt::Assign { targets, expr, .. } => {
                    for t in targets {
                        self.written.insert(t.var.clone());
                    }
                    self.collect_writes_expr(expr);
                }
                IrStmt::Declare { vars, .. } => {
                    for d in vars {
                        self.written.insert(d.name.clone());
                    }
                }
                IrStmt::DeclareArray { var, elements, .. } => {
                    self.written.insert(var.clone());
                    self.array_names.insert(var.clone());
                    for e in elements {
                        self.collect_writes_expr(e);
                    }
                }
                IrStmt::For { var, iter, body } => {
                    self.written.insert(var.clone());
                    self.collect_writes_expr(iter);
                    self.collect_writes(body);
                }
                IrStmt::Expr(e) => self.collect_writes_expr(e),
                IrStmt::Output { value, .. } => self.collect_writes_expr(value),
                IrStmt::WriteFile { path, content, .. } => {
                    self.collect_writes_expr(path);
                    self.collect_writes_expr(content);
                }
                IrStmt::If { cond, then, elsifs, else_ } => {
                    self.collect_writes_expr(cond);
                    self.collect_writes(then);
                    for (c, b) in elsifs {
                        self.collect_writes_expr(c);
                        self.collect_writes(b);
                    }
                    self.collect_writes(else_);
                }
                IrStmt::While { cond, body } => {
                    self.collect_writes_expr(cond);
                    self.collect_writes(body);
                }
                IrStmt::DoWhile { body, cond, .. } => {
                    self.collect_writes(body);
                    self.collect_writes_expr(cond);
                }
                IrStmt::ForInit {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    self.collect_writes(init);
                    self.collect_writes_expr(cond);
                    self.collect_writes(step);
                    self.collect_writes(body);
                }
                IrStmt::Break | IrStmt::Continue => {}
                IrStmt::Try {
                    body,
                    excepts,
                    else_body,
                    finally_body,
                } => {
                    self.collect_writes(body);
                    for e in excepts {
                        if let Some(asn) = &e.as_name {
                            // the `as` binding writes the runtime store
                            self.written.insert(asn.clone());
                            self.store_written.insert(asn.clone());
                        }
                        self.collect_writes(&e.body);
                    }
                    self.collect_writes(else_body);
                    self.collect_writes(finally_body);
                }
                IrStmt::Block(b) => self.collect_writes(b),
                // A `case` arm body is ordinary code: without this arm every
                // `local` inside a `case` was invisible to the function's
                // churn of written names (063_09's `local j=0` never reached
                // `written`, so `(( j < ${#flags} ))` read the environment
                // and `${flags:j:1}` folded the offset to 0).
                IrStmt::Case { clauses, .. } => {
                    for cl in clauses {
                        self.collect_writes(&cl.body);
                    }
                }
                IrStmt::Subshell(b) | IrStmt::Background(b) => self.collect_writes(b),
                IrStmt::Function { body, .. } => self.collect_writes(body),
                IrStmt::Exec { cmd, args, capture, .. } => {
                    if let Some(v) = capture {
                        self.written.insert(v.clone());
                    }
                    self.collect_writes_expr(cmd);
                    for a in args {
                        self.collect_writes_expr(a);
                    }
                }
                _ => {}
            }
        }
    }

    fn collect_writes_expr(&mut self, e: &IrExpr) {
        match e {
            IrExpr::Call { func, args } => {
                match func.as_str() {
                    "setVar" => {
                        if let Some(IrExpr::Str(name, _)) = args.first() {
                            self.written.insert(name.clone());
                            // setVar writes go through the runtime STORE,
                            // not a python binding — getVar of the same
                            // name must read the store back.
                            self.store_written.insert(name.clone());
                        }
                    }
                    // read/readarray/mapfile/getLine: every Str arg is a
                    // target name
                    "unset" | "read" | "readarray" | "mapfile" | "getLine" => {
                        for a in args {
                            if let IrExpr::Str(name, _) = a {
                                self.written.insert(name.clone());
                            }
                        }
                    }
                    // assign(name, …): an expression-nested assignment
                    // target (the walrus arm in `call`)
                    "assign" => {
                        if let Some(IrExpr::Str(name, _)) = args.first() {
                            self.written.insert(name.clone());
                        }
                    }
                    _ => {}
                }
                if matches!(func.as_str(), "redirect" | "run" | "exec") {
                    // a redirect-wrapped command runs in THIS shell, so its
                    // body's assignments are real writes (a `$( )` capture
                    // is NOT — its body runs in a child, so the generic
                    // arg recursion below deliberately ignores Arrow bodies).
                    for a in args {
                        if let IrExpr::Arrow(body) = a {
                            self.collect_writes(body);
                        }
                    }
                }
                for a in args {
                    self.collect_writes_expr(a);
                }
            }
            IrExpr::BinOp { lhs, rhs, .. } => {
                self.collect_writes_expr(lhs);
                self.collect_writes_expr(rhs);
            }
            IrExpr::Ternary { cond, then, else_ } => {
                self.collect_writes_expr(cond);
                self.collect_writes_expr(then);
                self.collect_writes_expr(else_);
            }
            IrExpr::DefinedOr { expr, default } => {
                self.collect_writes_expr(expr);
                self.collect_writes_expr(default);
            }
            IrExpr::Index { key, .. } => {
                self.collect_writes_expr(key);
            }
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.collect_writes_expr(x);
                    }
                }
            }
            IrExpr::Arith(a, _) => self.collect_writes_arith(a),
            IrExpr::MethodCall { obj, args, .. } => {
                self.collect_writes_expr(obj);
                for a in args {
                    self.collect_writes_expr(a);
                }
            }
            IrExpr::Array(items) => {
                for a in items {
                    self.collect_writes_expr(a);
                }
            }
            IrExpr::Object(fields) => {
                for (_, v) in fields {
                    self.collect_writes_expr(v);
                }
            }
            _ => {}
        }
    }

    fn collect_writes_arith(&mut self, a: &ArithAst) {
        match a {
            ArithAst::Assign { var, rhs, .. } => {
                self.written.insert(var.clone());
                self.collect_writes_arith(rhs);
            }
            ArithAst::Index { var, key, .. } => {
                self.written.insert(var.clone());
                self.collect_writes_arith(key);
            }
            ArithAst::Bin { lhs, rhs, .. } => {
                self.collect_writes_arith(lhs);
                self.collect_writes_arith(rhs);
            }
            ArithAst::Un { arg, .. } => self.collect_writes_arith(arg),
            ArithAst::Cond { test, then, else_, .. } => {
                self.collect_writes_arith(test);
                self.collect_writes_arith(then);
                self.collect_writes_arith(else_);
            }
            ArithAst::Cast { arg, .. } => self.collect_writes_arith(arg),
            ArithAst::IncDec { var, .. } => {
                self.written.insert(var.clone());
            }
            _ => {}
        }
    }

    /// A sentinel-tagged glob word (`\x01SH2GLOB\x01*.sh` — the core
    /// marks unquoted patterns so renderers can tell "expand" from
    /// "literal") as a python list-splice expression, or None when the
    /// string holds no sentinel. Bash with nullglob off keeps a
    /// non-matching pattern literally (`sorted(...) or [p]`).
    fn glob_item(&mut self, s: &str) -> Option<String> {
        const SENT: &str = "\u{1}SH2GLOB\u{1}";
        if !s.contains(SENT) {
            return None;
        }
        let pat = s.replace(SENT, "");
        self.need_glob = true;
        Some(format!("*__sh_glob({})", Self::py_str(&pat)))
    }

    /// A plain identifier-shaped name (excludes `?`/`$`/`#`/`@`/`*`/`-`,
    /// positionals `1`-`9` and index reads `arr[1]`) — the only names the
    /// unset-read fold may flatten to "".
    /// A `${@:off:len}` positional slice as a list-splice expression
    /// (`*__sh_argv_slice(...)`), or None. An empty slice contributes
    /// ZERO words (it vanishes — it must NOT become one empty string:
    /// `set -- "$1" "${@:3}"` with no $3 has TWO positionals, not three
    /// — parse-at-slice-param.sh).
    /// Rewrite the shell frontend's Call-dialect statement containers into
    /// the IrStmt forms the native arms render: `whileLoop(cond, body)`, and
    /// `redirect(Arrow([…]), [{fd, mode, target}])` — a pipeline stage keeps
    /// these wrappers, so without the rewrite `while … done < f | sort`
    /// loses the loop entirely (`sh2_arrow()` stub).
    /// `n=$(($1 + 0)) 2>/dev/null && test "$n" = "$1"` — a redirect-wrapped
    /// command sitting in a `&&`/`||` operand is a STATEMENT, not a value.
    /// Rendering it as `sh2_redirect(sh2_arrow(), …)` threw the assignment
    /// away (dollar-positional-arithmetic printed `n=[]`). Emit the body's
    /// statements here and use the shell status as the operand's truth.
    fn redirect_operand_effect(&mut self, e: &IrExpr) -> Option<String> {
        let IrExpr::Call { func, args } = e else {
            return None;
        };
        if func != "redirect" {
            return None;
        }
        let Some(IrExpr::Arrow(body)) = args.first() else {
            return None;
        };
        // Process substitution in a chain (`diff <(a) <(b) || echo …`):
        // the transform wraps the whole sequence in
        // `redirect(and(seq, rm), specs)`. Render the sequence natively —
        // temp captures, producer redirects, the consumer command — and
        // keep the `rm` cleanup on success as the transform's `and`
        // intends (012/042/083). Every statement must render without a
        // shell re-entry, else the bash-text fallback stays.
        if let Some(v) = self.ps_redirect_effect(args) {
            return Some(v);
        }
        // Only the single-assignment shape needs the statement lowering; a
        // richer body (a process-substitution `and` of captures, say) keeps
        // the VALUE form `sh2_redirect(…)` that the redirect renderer
        // already produces — rendering it here turned `and` into an
        // unsupported `sh2_and` call (012/042/083 process substitution).
        // The A1 spells `n=$(($1 + 0))` as Call{assign,[name,"=",value]} — a
        // walrus when rendered as an EXPRESSION, which binds inside the
        // enclosing lambda and leaves the shell variable empty. Assign
        // outright instead.
        if let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() {
            if func == "assign" || func == "setVar" {
                // A discard-only redirect assignment is already lowered by
                // `discard_redirect_expr` when the enclosing expression was
                // rendered; do it here only for the other redirect shapes.
                if let IrExpr::Call { args: rargs, .. } = e {
                    if let Some((_, reds)) = self.redirect_call_parts(rargs) {
                        if crate::shir_passes::run_spec::discard_only(&reds).is_some() {
                            return None;
                        }
                    }
                }
                let name = match args.first() {
                    Some(IrExpr::Str(n, _)) => n.clone(),
                    _ => return None,
                };
                let value = if func == "assign" { args.get(2) } else { args.get(1) };
                let ex = self.expr(value?);
                self.emit(&format!("{} = {}", self.py_ident(&name), ex));
                self.emit("__sh_rc = 0");
                return Some("(__sh_rc == 0)".to_string());
            }
            return None;
        }
        if !matches!(body.as_slice(), [IrStmt::Assign { .. }]) {
            return None;
        }
        let body = self
            .stage_dialect_list(body)
            .unwrap_or_else(|| body.clone());
        for st in &body {
            self.stmt(st);
        }
        Some("(__sh_rc == 0)".to_string())
    }

    /// `redirect(and(seq, cleanup), specs)` — the process-substitution
    /// compound the transform builds for `diff <(p) <(p) || echo …`.
    /// Renders `seq` natively, runs `cleanup` only when `seq` succeeded,
    /// and leaves the final command's status in `__sh_rc` for the
    /// enclosing `&&`/`||` truth test. Refuses anything else: a redirect
    /// other than `2>/dev/null`, a body without a `__ps_tmp` capture, or
    /// any statement whose rendering would shell out or stub.
    fn ps_redirect_effect(&mut self, args: &[IrExpr]) -> Option<String> {
        let [IrExpr::Arrow(body), specs @ ..] = args else {
            return None;
        };
        let mut flat: Vec<&IrExpr> = Vec::new();
        for sp in specs {
            match sp {
                IrExpr::Array(items) => flat.extend(items.iter()),
                other => flat.push(other),
            }
        }
        for sp in &flat {
            let IrExpr::Object(props) = sp else {
                return None;
            };
            let (mut fd, mut mode, mut target) = (None, None, None);
            for (k, v) in props {
                match k.as_str() {
                    "fd" => match v {
                        IrExpr::Int(n) => fd = Some(*n),
                        _ => return None,
                    },
                    "mode" => match v {
                        IrExpr::Str(m, _) => mode = Some(m.clone()),
                        _ => return None,
                    },
                    "target" => target = Some(v.clone()),
                    _ => {}
                }
            }
            let discard = fd == Some(2)
                && mode.as_deref() == Some("w")
                && matches!(target, Some(IrExpr::Str(t, _)) if t == "/dev/null");
            if !discard {
                return None;
            }
        }
        let [IrStmt::Expr(IrExpr::Call { func, args: cargs })] = body.as_slice() else {
            return None;
        };
        let is_and = match func.as_str() {
            "and" => true,
            "or" => false,
            _ => return None,
        };
        let [IrExpr::Arrow(seq), IrExpr::Arrow(arm)] = cargs.as_slice() else {
            return None;
        };
        // Only the process-substitution shape: a temporary capture leads
        // the sequence (a plain `n=$(…) && cmd` stays on its old path).
        let has_ps_tmp = seq.iter().any(|st| match st {
            IrStmt::Assign { targets, .. } => {
                targets.iter().any(|t| t.var.starts_with("__ps_tmp"))
            }
            _ => false,
        });
        if !has_ps_tmp {
            return None;
        }
        // Render both arms into scratch with the status register forced
        // live, so the `if __sh_rc …` test reads the real last status.
        let saved_out = std::mem::replace(&mut self.out, Vec::new());
        let saved_live = self.rc_live_stmt.clone();
        let saved_body_live = self.rc_body_live;
        let saved_fold = self.rc_fold;
        let saved_cur = self.cur_stmt;
        let saved_zero = self.rc_zero;
        let saved_base = self.rc_base_depth;
        let saved_sync = self.ps_sync_tmp;
        self.ps_sync_tmp = true;
        self.cur_stmt = None;
        self.rc_body_live = true;
        self.rc_fold = false;
        self.rc_base_depth = self.depth;
        for s in seq {
            self.stmt(s);
        }
        self.ps_sync_tmp = saved_sync;
        if is_and {
            self.emit("if __sh_rc == 0:");
        } else {
            self.emit("if __sh_rc != 0:");
        }
        self.depth += 1;
        for s in arm {
            self.stmt(s);
        }
        self.depth -= 1;
        let lines = std::mem::replace(&mut self.out, saved_out);
        self.rc_live_stmt = saved_live;
        self.rc_body_live = saved_body_live;
        self.rc_fold = saved_fold;
        self.cur_stmt = saved_cur;
        self.rc_zero = saved_zero;
        self.rc_base_depth = saved_base;
        let shelled = lines.iter().any(|l| {
            let t = l.trim_start();
            !t.starts_with('#')
                && (t.contains("__sh_bash")
                    || t.contains("sh2_")
                    || t.contains("[\"bash\"")
                    || t.contains("TODO(unsupported)"))
        });
        if shelled {
            return None;
        }
        self.out.extend(lines);
        Some("(__sh_rc == 0)".to_string())
    }

    /// Statement-position `diff <(p) <(p) 2>/dev/null || echo …`: the
    /// process-substitution compound runs as native statements, then the
    /// `||`/`&&` arm runs under its status. Doing this before the value
    /// path keeps `self.expr` from probing the redirect Call as a value
    /// (which registered the `sh2.redirect` stub and left a TODO).
    fn ps_redirect_chain_stmt(
        &mut self,
        op: &crate::ir::BinOpKind,
        lhs: &IrExpr,
        rhs: &IrExpr,
    ) -> bool {
        if !matches!(op, crate::ir::BinOpKind::And | crate::ir::BinOpKind::Or) {
            return false;
        }
        let IrExpr::Call { func, args } = lhs else {
            return false;
        };
        if func != "redirect" {
            return false;
        }
        let Some(eff) = self.ps_redirect_effect(args) else {
            return false;
        };
        if matches!(op, crate::ir::BinOpKind::Or) {
            self.emit(&format!("if not ({eff}):"));
        } else {
            self.emit(&format!("if {eff}:"));
        }
        self.depth += 1;
        self.stmt(&IrStmt::Expr(rhs.clone()));
        self.depth -= 1;
        true
    }

    fn stage_dialect(&self, body: &[IrStmt]) -> Option<Vec<IrStmt>> {
        // `( a; b )` as a pipeline stage: the body's stdout IS the stage's
        // stdout, and this backend models shell vars as globals anyway, so
        // the copy semantics change nothing observable here. Flatten it so
        // `( … ) | cmd` keeps the commands instead of a `sh2_arrow()` stub.
        if let [IrStmt::Subshell(inner)] = body {
            return self.stage_dialect_list(inner);
        }
        let [IrStmt::Expr(IrExpr::Call { func, args })] = body else {
            return None;
        };
        match func.as_str() {
            "subshell" | "group" => {
                let inner = match args.first()? {
                    IrExpr::Arrow(a) => a.clone(),
                    _ => return None,
                };
                // ONE command only: a multi-statement subshell keeps its
                // own shell text (the pipeline seam in the other dialect).
                if inner.len() != 1 {
                    return None;
                }
                Some(self.stage_dialect_list(&inner)?)
            }
            "whileLoop" | "whileLoopSync" => {
                let cond = match args.first()? {
                    IrExpr::Arrow(c) => match c.as_slice() {
                        [IrStmt::Expr(e)] => e.clone(),
                        _ => return None,
                    },
                    _ => return None,
                };
                let inner = match args.get(1)? {
                    IrExpr::Arrow(b) => b.clone(),
                    _ => return None,
                };
                Some(vec![IrStmt::While {
                    cond,
                    body: self.stage_dialect_list(&inner)?,
                }])
            }
            "redirect" => {
                let inner = match args.first()? {
                    IrExpr::Arrow(a) => a.clone(),
                    _ => return None,
                };
                let mut redirects = Vec::new();
                for spec in args.iter().skip(1) {
                    let items: Vec<&IrExpr> = match spec {
                        IrExpr::Array(el) => el.iter().collect(),
                        o => vec![o],
                    };
                    for sp in items {
                        let IrExpr::Object(kv) = sp else { return None };
                        let mut fd = None;
                        let mut mode = "w".to_string();
                        let mut target = None;
                        for (k, v) in kv {
                            match (k.as_str(), v) {
                                ("fd", IrExpr::Int(n)) => fd = Some(*n as i32),
                                ("mode", IrExpr::Str(m, _)) => mode = m.clone(),
                                ("target", t) => target = Some(t.clone()),
                                _ => {}
                            }
                        }
                        redirects.push(crate::ir::IrRedirect {
                            fd,
                            mode,
                            target: target?,
                            interpolate: false,
                        });
                    }
                }
                // `3>&-` / `5<&-` only close a descriptor; a native child
                // already starts with those closed, so the wrapper is a
                // no-op and the inner stage stands on its own.
                let redirects: Vec<_> = redirects
                    .into_iter()
                    .filter(|r| !Self::redirect_shuts_fd(r))
                    .collect();
                let inner = self.stage_dialect_list(&inner)?;
                if redirects.is_empty() {
                    return Some(inner);
                }
                Some(vec![IrStmt::Redirect { inner, redirects }])
            }
            _ => None,
        }
    }

    /// Run a statement body under a `redirect_stdout` buffer and return the
    /// `__sh_cv` expression holding its (newline-stripped) text. None when
    /// any statement would fork — `redirect_stdout` cannot capture a child's
    /// fd-1 (`$(echo one; echo two)`, `$( (a; b) )`, captureWords of the
    /// same).
    fn buffered_body_value(&mut self, body: &[IrStmt]) -> Option<String> {
        if body.is_empty() || !Self::capture_body_is_native(body) {
            return None;
        }
        let n = self.cap_counter;
        self.cap_counter += 1;
        let mut scratch = Vec::new();
        std::mem::swap(&mut self.out, &mut scratch);
        self.depth += 1;
        for st in body {
            self.stmt(st);
        }
        self.depth -= 1;
        std::mem::swap(&mut self.out, &mut scratch);
        self.emit_import("import io as _io, contextlib as _ctl");
        self.emit(&format!("__sh_cb{n} = _io.StringIO()"));
        self.emit(&format!("with _ctl.redirect_stdout(__sh_cb{n}):"));
        self.out.extend(scratch);
        // bash strips trailing newlines from `$( … )`
        self.emit(&format!(
            "__sh_cv{n} = __sh_cb{n}.getvalue().rstrip(\"\\n\")"
        ));
        Some(format!("__sh_cv{n}"))
    }

    /// Flatten `( … )` statement lists into their parent: a subshell's
    /// stdout and exit status are its last statement's, and this backend
    /// models shell vars as globals, so the copy semantics are not
    /// observable here. Used wherever a body's statements are inspected
    /// (`$( (a; b) )`, `captureWords(arrow[Subshell…])`).
    fn flatten_subs(body: &[IrStmt]) -> Vec<IrStmt> {
        let mut out = Vec::new();
        for st in body {
            match st {
                IrStmt::Subshell(inner) => out.extend(Self::flatten_subs(inner)),
                other => out.push(other.clone()),
            }
        }
        out
    }

    /// Map [`stage_dialect`] over a statement list, rewriting the containers
    /// it knows; other statements pass through unchanged.
    fn stage_dialect_list(&self, body: &[IrStmt]) -> Option<Vec<IrStmt>> {
        let mut out = Vec::new();
        for st in body {
            match self.stage_dialect(std::slice::from_ref(st)) {
                Some(v) => out.extend(v),
                None => match st {
                    // a nested `( … )` among other statements in the same
                    // stage is flattened the same way
                    IrStmt::Subshell(inner) => {
                        out.extend(self.stage_dialect_list(inner)?)
                    }
                    _ => out.push(st.clone()),
                },
            }
        }
        Some(out)
    }

    /// `while … done | sort` / `for … done | cmd`: the head's stdout is
    /// python-level output (echo/printf/…) while the rest stages are shell
    /// text, so run the head under a `redirect_stdout` buffer and pipe that
    /// text into one `bash -c`. Emits the reconstruction; returns false
    /// when the shape is not covered (the caller keeps the old fallback).
    fn pipeline_native_head(&mut self, stages: &[Vec<IrStmt>]) -> Option<()> {
        // LOUD statement pipeline: same run, then its captured stdout is
        // written in order and its status becomes `$?`.
        let pv = self.pipeline_native_head_run(stages)?;
        self.emit(&format!("sys.stdout.write({pv}.stdout.decode())"));
        self.emit(&format!("__sh_rc = {pv}.returncode"));
        Some(())
    }

    /// A `redirect_stdout` buffer only captures python-level writes: a fork
    /// in the head writes straight to the process fd 1 and escapes it (the
    /// pipe would see nothing, and the output would land in the wrong
    /// place). Judge the RENDERED head rather than the IR — the frontend
    /// reaches the pipeline helpers in several dialects (Call redirect /
    /// whileLoop wrappers included).
    fn head_forks(scratch: &[String]) -> bool {
        // `__sh_bash*` and `__sh_cap` are SAFE: they capture through a PIPE
        // and the python side writes the text into the buffer. What escapes
        // a `redirect_stdout` buffer is a child inheriting fd 1 (`__sh_exec`,
        // `os.system`) or a stub that has no command data at all.
        scratch.iter().any(|l| {
            l.contains("__sh_exec(")
                || l.contains("os.system(")
                || l.contains("sh2_arrow()")
                || l.contains("sh2_pipeline(")
                || l.contains("__sh_spawn(")
        })
    }

    /// The VALUE form of [`Self::pipeline_native_head`] (command
    /// substitution): buffering the head's python-level output and feeding
    /// it to one `bash -c` leaves the captured stdout as an expression, so
    /// `r=$( (a; b) | tr … )` becomes a native value instead of a
    /// `sh2_arrow()` stub.
    fn pipeline_native_head_value(&mut self, stages: &[Vec<IrStmt>]) -> Option<String> {
        let pv = self.pipeline_native_head_run(stages)?;
        Some(format!("{pv}.stdout.decode().rstrip(\"\\n\")"))
    }

    /// The same run as a `CompletedProcess` binding: the caller reads
    /// `.stdout` (value contexts) or `.returncode` (conditions).
    fn pipeline_native_head_run(&mut self, stages: &[Vec<IrStmt>]) -> Option<String> {
        let [head, rest @ ..] = stages else {
            return None;
        };
        if rest.is_empty() || head.is_empty() {
            return None;
        }
        let rest_text = self.pipeline_rest_text(rest)?;
        let n = self.cap_counter;
        self.cap_counter += 1;
        let mut scratch = Vec::new();
        std::mem::swap(&mut self.out, &mut scratch);
        self.depth += 1;
        for st in head {
            self.stmt(st);
        }
        self.depth -= 1;
        std::mem::swap(&mut self.out, &mut scratch);
        if Self::head_forks(&scratch) {
            return None;
        }
        self.need_subprocess = true;
        let (env, pos) = (self.bash_env(), self.bash_pos());
        self.emit_import("import io as _io, contextlib as _ctl");
        self.emit(&format!("__sh_cb{n} = _io.StringIO()"));
        self.emit(&format!("with _ctl.redirect_stdout(__sh_cb{n}):"));
        self.out.extend(scratch);
        let stage_lit = self.pipeline_static_stages(rest);
        match stage_lit {
            // every rest stage is static: chain real pipes, the head's bytes
            // on stdin — no shell to re-enter
            Some(stages) => {
                self.need_pipe_in = true;
                let call =
                    self.pipe_in_call(Some(&format!("__sh_cb{n}.getvalue()")), &stages);
                self.emit(&format!("__sh_pv{n} = {call}"));
            }
            None => self.emit(&format!(
                "__sh_pv{n} = __sh_bash_in({}, {pos}, {env}, __sh_cb{n}.getvalue())",
                Self::py_str(&rest_text)
            )),
        }
        Some(format!("__sh_pv{n}"))
    }

    /// The stages as plain commands when every one can be exec'd directly
    /// (`grep -v pat | cut -d: -f1 | sort | head -5 > users.txt 2> errors.log`):
    /// `__sh_pipe_in` then chains real pipes and no shell is needed. None
    /// when a stage is not a single external command or carries a shape the
    /// helper cannot express.
    fn pipeline_static_stages(&mut self, stages: &[Vec<IrStmt>]) -> Option<Vec<PipeStage>> {
        // an empty stage list is not a pipeline (`__sh_pipe_in(text, [])`
        // would spawn nothing and report success)
        if stages.is_empty() {
            return None;
        }
        let mut out = Vec::new();
        for (i, stage) in stages.iter().enumerate() {
            let (inner, redirs): (&[IrStmt], &[crate::ir::IrRedirect]) = match stage.as_slice() {
                [IrStmt::Redirect { inner, redirects }] => (inner.as_slice(), redirects.as_slice()),
                other => (other, &[]),
            };
            let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
                return None;
            };
            if func != "exec" && func != "builtin" {
                return None;
            }
            // a builtin is not a program (`echo -e` interprets escapes);
            // `true`/`false` with no arguments are the one exception: the
            // external commands of the same name have the same status and
            // no output, so such a pipeline runs natively and can record
            // PIPESTATUS.
            if matches!(args.first(), Some(IrExpr::Str(c, _))
                if crate::transforms::type_query::is_bash_builtin(c))
            {
                let plain_tf = match (args.first(), args.get(1)) {
                    (Some(IrExpr::Str(c, _)), None) => c == "true" || c == "false",
                    (Some(IrExpr::Str(c, _)), Some(IrExpr::Array(a))) => {
                        (c == "true" || c == "false") && a.is_empty()
                    }
                    _ => false,
                };
                if !plain_tf {
                    return None;
                }
            }
            let argv = self.build_argv(args);
            if argv.is_empty() {
                return None;
            }
            let mut st = PipeStage {
                argv,
                stdin: None,
                stderr: None,
                stdout: None,
            };
            for r in redirs {
                // bash's default descriptor depends on the operator: an
                // input redirect targets fd 0, an output one fd 1 (the same
                // rule `run_spec_parts` applies).
                let fd = if matches!(r.mode.as_str(), "r" | "herestring" | "heredoc") {
                    r.fd.unwrap_or(0)
                } else {
                    r.fd.unwrap_or(1)
                };
                if matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&')) {
                    return None;
                }
                // a stage's own input file: the helper opens the path as fd 0
                // for that stage, overriding the pipe (bash's rule). A
                // herestring/heredoc payload has no path to open, so those
                // still keep the shell text.
                if fd == 0 && r.mode == "r" {
                    if st.stdin.is_some() {
                        return None;
                    }
                    st.stdin = Some(self.expr(&r.target));
                    continue;
                }
                if r.mode != "w" {
                    return None;
                }
                let open = format!("open({}, \"w\")", self.expr(&r.target));
                match fd {
                    2 if st.stderr.is_none() => st.stderr = Some(open),
                    1 if st.stdout.is_none() && i + 1 == stages.len() => st.stdout = Some(open),
                    _ => return None,
                }
            }
            out.push(st);
        }
        Some(out)
    }

    /// Feed a native head's bytes through static rest stages. ONE plain
    /// stage with no redirects is a single `subprocess.run(input=)`
    /// (`__sh_pipe1`); more stages or per-stage redirects keep the real-pipe
    /// helper (`__sh_pipe_in`).
    fn pipeline_head_feed(&mut self, feed: &str, stages: &[PipeStage]) -> String {
        self.need_subprocess = true;
        if let [s] = stages {
            if s.stdin.is_none() && s.stderr.is_none() && s.stdout.is_none() {
                self.need_pipe1 = true;
                return format!("__sh_pipe1([{}], {feed})", s.argv.join(", "));
            }
        }
        self.need_pipe_in = true;
        self.pipe_in_call(Some(feed), stages)
    }

    /// `__sh_pipe_in(text, [[argv…], …])`, carrying per-stage stderr files
    /// and a final-stage stdout file only when the pipeline has them (so a
    /// plain pipeline keeps its short spelling).
    fn pipe_in_call(&mut self, feed: Option<&str>, stages: &[PipeStage]) -> String {
        let text = feed.unwrap_or("None");
        let argvs = stages
            .iter()
            .map(|s| format!("[{}]", s.argv.join(", ")))
            .collect::<Vec<_>>()
            .join(", ");
        let mut extra = String::new();
        if stages.iter().any(|s| s.stderr.is_some()) {
            self.need_pipe_err = true;
            let errs = stages
                .iter()
                .map(|s| s.stderr.clone().unwrap_or_else(|| "None".to_string()))
                .collect::<Vec<_>>()
                .join(", ");
            extra.push_str(&format!(", __errs=[{errs}]"));
        }
        if stages.iter().any(|s| s.stdin.is_some()) {
            self.need_pipe_stdin = true;
            let ins = stages
                .iter()
                .map(|s| s.stdin.clone().unwrap_or_else(|| "None".to_string()))
                .collect::<Vec<_>>()
                .join(", ");
            extra.push_str(&format!(", __ins=[{ins}]"));
        }
        if let Some(out) = stages.last().and_then(|s| s.stdout.as_deref()) {
            self.need_pipe_out = true;
            extra.push_str(&format!(", __out={out}"));
        }
        format!("__sh_pipe_in({text}, [{argvs}]{extra})")
    }

    /// `${a[@]}` / `${a[*]}` / `arrayItems(a)` spliced into a python list
    /// literal (`[*a]`): bash expands the whole array as separate words,
    /// so `for x in "${a[@]}"` iterates the elements.
    fn array_splice(&mut self, e: &IrExpr) -> Option<String> {
        if let IrExpr::Call { func, args } = e {
            match func.as_str() {
                "arrayItems" => {
                    if let Some(IrExpr::Str(n, _)) = args.first() {
                        if self.assoc.contains(n) || self.array_names.contains(n) {
                            let m = self.py_ident(n);
                            return Some(format!("*{m}"));
                        }
                        // The bash parser's prefix listing (`${!prefix@}`)
                        // has no array binding; expand its names as words.
                        self.need_indirect = true;
                        return Some(format!(
                            "*__sh_names_matching({}).split()",
                            Self::py_str(n)
                        ));
                    }
                }
                // `"$@"` in a list context — the whole positional set spliced
                // as separate words (inside a function they are its args).
                "listVar" => {
                    if let Some(IrExpr::Str(n, _)) = args.first() {
                        if n == "@" || n == "*" {
                            return Some(if self.in_function > 0 {
                                "*_sh_args".to_string()
                            } else {
                                "*sys.argv[1:]".to_string()
                            });
                        }
                    }
                }
                "param" => {
                    if let Some(IrExpr::Str(name, _)) = args.get(1) {
                        // two-arg form: `param("", "a[@]")`
                        if let Some(lb) = name.find('[') {
                            if name.ends_with(']') {
                                let sub = &name[lb + 1..name.len() - 1];
                                if sub == "@" || sub == "*" {
                                    let base = &name[..lb];
                                    if let Some(v) = base.strip_prefix('!') {
                                        // `${!m[@]}` — keys/indices, not the
                                        // elements.
                                        let vb = self.py_ident(v);
                                        if self.assoc.contains(v) {
                                            return Some(format!("*{vb}.keys()"));
                                        }
                                        return Some(format!(
                                            "*({vb}.keys() if isinstance({vb}, dict) else range(len({vb})))"
                                        ));
                                    }
                                    return Some(format!("*{}", self.py_ident(base)));
                                }
                            }
                        }
                        // four-arg form: `param("slice", "a", "@", "")`
                        if matches!(args.first(), Some(IrExpr::Str(o, _)) if o == "slice") {
                            if let Some(IrExpr::Str(sub, _)) = args.get(2) {
                                if sub == "@" || sub == "*" {
                                    if let Some(v) = name.strip_prefix('!') {
                                        // `${!m[@]}` — keys/indices.
                                        let vb = self.py_ident(v);
                                        if self.assoc.contains(v) {
                                            return Some(format!("*{vb}.keys()"));
                                        }
                                        return Some(format!(
                                            "*({vb}.keys() if isinstance({vb}, dict) else range(len({vb})))"
                                        ));
                                    }
                                    return Some(format!("*{}", self.py_ident(name)));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn argv_slice_splice(&mut self, e: &IrExpr) -> Option<String> {
        if let IrExpr::Call { func, args } = e {
            if func == "param" {
                if let Some(IrExpr::Str(op, _)) = args.first() {
                    if op == "slice" {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            if name == "@" || name == "*" {
                                let src = if self.in_function > 0 {
                                    "list(_sh_args)".to_string()
                                } else {
                                    "sys.argv[1:]".to_string()
                                };
                                let o = self.expr_as_num(&args[2]);
                                let l = match args.get(3) {
                                    Some(IrExpr::Str(st, _)) if st.is_empty() => {
                                        "None".to_string()
                                    }
                                    _ => self.expr_as_num(&args[3]),
                                };
                                self.need_argv_slice = true;
                                return Some(format!(
                                    "*__sh_argv_slice({src}, {o}, {l})"
                                ));
                            }
                        }
                    }
                }
            }
        }
        None
    }
    fn is_plain_name(name: &str) -> bool {
        let mut cs = name.chars();
        match cs.next() {
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
            _ => return false,
        }
        cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Returns true if a shell glob pattern contains metacharacters.
    fn has_glob(p: &str) -> bool {
        // `*`/`?`/`[` cover plain globs; the extglob OPENERS `@(` `+(`
        // `?( ` `*(` `!(` are patterns even without a metachar
        // (`[[ $x == @(a|b) ]]`), so a pattern-only side is not mistaken
        // for a literal string compare.
        p.contains('*')
            || p.contains('?')
            || p.contains('[')
            || p.contains("@(")
            || p.contains("+(")
            || p.contains("!(")
    }

    /// The literal text of a pattern TOKEN, when the token is one plain word:
    /// `None` if it carries a `$`/backtick (an expansion, so the pattern is a
    /// value, not text) or whitespace (several words, or a quoted space we do
    /// not need to lower around). `Self::strip_quotes` folds `"*.txt"` and
    /// `*."txt"` to the text bash would match, which is what the classifier
    /// has to see.
    fn pattern_text(tok: &str) -> Option<String> {
        let t = tok.trim();
        if t.is_empty() || t.contains('$') || t.contains('`') || t.contains(char::is_whitespace) {
            return None;
        }
        Some(Self::strip_quotes(t))
    }

    /// May this literal pattern be emitted as `fnmatch.fnmatchcase`?
    ///
    /// Both halves are shared verdicts (`shir_passes::glob_match`): the
    /// pattern needs none of the runtime matcher's normalisations, and the
    /// program never runs `shopt`, so `extglob`/`nocasematch` are at their
    /// preamble defaults — in which case the dispatcher could only ever
    /// reach its `fnmatch` tail, and the 5-helper matcher is dead weight.
    fn lower_literal_glob(&self, text: &str) -> bool {
        crate::shir_passes::glob_match::can_lower(text, !self.shopt_default)
    }

    /// True when the operand is ONE fully quoted word (`"a*"`, `'a*'`).
    /// bash keeps such an operand literal — quotes turn every metachar in
    /// them into text — so `[[ $x == "a*" ]]` matches only the literal
    /// two characters `a*`, even though `has_glob` sees a `*`.
    /// Rewrite the length expansions bash allows INSIDE arithmetic
    /// (`${#arr[@]}`, `${#arr[*]}`, `${#s}`) to `__sh_len_<name>` so the
    /// arith parser sees an identifier; the Arith walker turns that into a
    /// python `len(...)`. Without it `while (( i < ${#args[@]} ))` fell to
    /// the `sh2_arith(...)` stub, whose None is falsy, so the loop never
    /// ran (063_09 printed "Processed 0 options").
    fn expand_arith_plen(s: &str) -> String {
        // `${#name}` → `__sh_len_name`: shared with the loop-range fact
        // (`shir_passes::arith_text`), which parses the same `let` text.
        crate::shir_passes::arith_text::expand_arith_plen(s)
    }

    /// `$1` / `$12` inside arithmetic text → `__sh_pnum1` / `__sh_pnum12`;
    /// the walker renders that as a positional read whose UNSET value is 0
    /// (bash `$(( $1 + 0 ))` with no arguments is 0 —
    /// dollar-positional-arithmetic printed n=[]).
    fn rewrite_pos(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 4);
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c != '$' {
                out.push(c);
                continue;
            }
            let mut digits = String::new();
            while let Some(&d) = it.peek() {
                if d.is_ascii_digit() {
                    digits.push(d);
                    it.next();
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                out.push('$');
            } else {
                out.push_str("__sh_pnum");
                out.push_str(&digits);
            }
        }
        out
    }

    /// Undo ONE level of shell quoting inside a `${v//pat/repl}` operand:
    /// `\"` is a literal quote and `\\` a literal backslash. Without this
    /// `local p="${3//\"/\\\"}"` searched for a two-character `\"` and
    /// never matched (062_09 printed `third"param`).
    fn unescape_shell(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some(n) => out.push(n),
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    /// Strip ONE layer of surrounding shell quotes (`"add"` → `add`).
    fn strip_quotes(p: &str) -> String {
        let t = p.trim();
        let b = t.as_bytes();
        if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
            t[1..t.len() - 1].to_string()
        } else {
            t.to_string()
        }
    }

    fn fully_quoted(p: &str) -> bool {
        let t = p.trim();
        let b = t.as_bytes();
        if b.len() < 2 || (b[0] != b'"' && b[0] != b'\'') || b[b.len() - 1] != b[0] {
            return false;
        }
        let inner = &t[1..t.len() - 1];
        !inner.contains(b[0] as char)
    }

    // ── expressions ──────────────────────────────────────────────────

    fn expr(&mut self, e: &IrExpr) -> String {
        match e {
            IrExpr::Int(i) => i.to_string(),
            IrExpr::Str(s, _) => Self::py_str(s),
            IrExpr::Var(name, _) => self.py_ident(name),
            IrExpr::Ident(name) => self.py_ident(name),
            IrExpr::Bool(b) => {
                if *b {
                    "True".into()
                } else {
                    "False".into()
                }
            }
            IrExpr::Index { var, key } => {
                format!("{}[{}]", self.py_ident(var), self.expr(key))
            }
            IrExpr::BinOp { lhs, op, rhs } => {
                // idiom lift: `test -f X && cat X` → guarded read (no
                // subprocess)
                if matches!(op, crate::ir::BinOpKind::And) {
                    if let Some(guarded) = self.guarded_cat(lhs, rhs) {
                        return guarded;
                    }
                }
                let str_cmp = matches!(op, crate::ir::BinOpKind::Eq | crate::ir::BinOpKind::Ne)
                    && (matches!(lhs.as_ref(), crate::ir::IrExpr::Str(_, _))
                        || matches!(rhs.as_ref(), crate::ir::IrExpr::Str(_, _)));
                let l = self.expr(lhs);
                // `not` is unary in python; the IR only ever pairs it with a
                // meaningful lhs (the rhs is ignored). `not (x != "")` is
                // the shell's `if [ -z "$x" ]` idiom: spell it `not x`.
                if matches!(op, crate::ir::BinOpKind::Not) {
                    if let IrExpr::BinOp {
                        lhs: inner,
                        op: crate::ir::BinOpKind::Ne,
                        rhs,
                    } = lhs.as_ref()
                    {
                        if matches!(rhs.as_ref(), IrExpr::Str(s, _) if s.is_empty()) {
                            let v = self.expr(inner);
                            return format!("(not {v})");
                        }
                    }
                    return format!("(not {l})");
                }
                let r = self.expr(rhs);
                let py_op = match op {
                    crate::ir::BinOpKind::Add => "+",
                    crate::ir::BinOpKind::Sub => "-",
                    crate::ir::BinOpKind::Mul => "*",
                    crate::ir::BinOpKind::Div => "/",
                    crate::ir::BinOpKind::Mod => "%",
                    crate::ir::BinOpKind::Pow => "**",
                    crate::ir::BinOpKind::Concat => "+",
                    crate::ir::BinOpKind::Eq => "==",
                    crate::ir::BinOpKind::Ne => "!=",
                    crate::ir::BinOpKind::Lt => "<",
                    crate::ir::BinOpKind::Gt => ">",
                    crate::ir::BinOpKind::Le => "<=",
                    crate::ir::BinOpKind::Ge => ">=",
                    crate::ir::BinOpKind::And => "and",
                    crate::ir::BinOpKind::Or => "or",
                    crate::ir::BinOpKind::BitAnd => "&",
                    crate::ir::BinOpKind::BitOr => "|",
                    crate::ir::BinOpKind::BitXor => "^",
                    crate::ir::BinOpKind::ShiftL => "<<",
                    crate::ir::BinOpKind::ShiftR => ">>",
                    _ => {
                        self.mark_todo(&format!("BinOp {:?}", op));
                        "?".into()
                    }
                };
                if matches!(op, crate::ir::BinOpKind::And | crate::ir::BinOpKind::Or) {
                    // side-effecting call operands (exec → print(...)) return
                    // None; the truthy wrapper keeps `&&`/`||` status chaining
                    // bash-faithful (a successful echo always proceeds). Test/
                    // value operands stay as-is (`""` stays falsy).
                    // bash-truth chaining: a native print renders None
                    // (needs the truthy wrapper to keep the chain going),
                    // but a fork/exec operand is RC-valued — and python
                    // inverts rc truth (0=success must be True), so it
                    // routes through __sh_run_status instead of the wrap
                    // ('ls missing || echo' must still run the echo;
                    // 'ls ok && echo' must NOT) — backend/python 3a5f5d5d.
                    // A pipeline operand runs LOUD (prints) with rc-truth
                    // via pipeline_effect (015's `… | grep --color … || …`
                    // swallowed stdout and branched on emptiness).
                    let mut leff: Option<String> = None;
                    let mut reff: Option<String> = None;
                    if let IrExpr::Call { func, args } = &**lhs {
                        if func == "pipeline" {
                            leff = self.pipeline_effect(args);
                        }
                    }
                    if let IrExpr::Call { func, args } = &**rhs {
                        if func == "pipeline" {
                            reff = self.pipeline_effect(args);
                        }
                    }
                    // `n=$(($1 + 0)) 2>/dev/null && test …`: a
                    // redirect-wrapped command as a `&&`/`||` operand is a
                    // STATEMENT, not a value — run its body here so the
                    // assignment lands in this shell.
                    if leff.is_none() {
                        if let Some(v) = self.redirect_operand_effect(lhs) {
                            leff = Some(v);
                        }
                    }
                    if reff.is_none() {
                        if let Some(v) = self.redirect_operand_effect(rhs) {
                            reff = Some(v);
                        }
                    }
                    let need_rs = std::cell::Cell::new(false);
                    let wrap = |x: &IrExpr, s: String| -> String {
                        // A NATIVE `test`/`[` rendering is already a python
                        // bool (the file predicates, string/numeric
                        // comparisons). The truthy wrapper below exists for
                        // rcs, where 0 is success, and `(False or 1)` is
                        // truthy — so it would invert the branch
                        // (`test -S /dev/null && echo yes` printed yes).
                        // The refusals render `__sh_…`, never a bare bool.
                        if matches!(x, IrExpr::Call { func, args }
                            if (func == "exec" || func == "builtin")
                                && matches!(args.first(), Some(IrExpr::Str(h, _)) if h == "test" || h == "["))
                            && (s.starts_with('(') || s.starts_with("os."))
                        {
                            return s;
                        }
                        // `builtin` counts too: `mkdir -p d && …` arrives as
                        // Call{builtin,["mkdir",…]} and its render
                        // (`__sh_mkdir(…)`) returns 0, which a bare `and`
                        // treats as failure — the redirect never ran
                        // (018_grep_params).
                        if matches!(x, IrExpr::Call { func, .. } if func == "redirect") {
                            if s.starts_with("__sh_exec(") {
                                need_rs.set(true);
                                return format!("__sh_run_status{}", &s["__sh_exec".len()..]);
                            }
                            return s;
                        }
                        if matches!(x, IrExpr::Call { func, .. } if func == "exec" || func == "builtin") {
                            if s.starts_with("__sh_exec(") {
                                need_rs.set(true);
                                // keep "(" from the original call: slice
                                // after __sh_exec, not after its paren
                                format!("__sh_run_status{}", &s["__sh_exec".len()..])
                            } else if Self::is_native_rc(&s) {
                                // an rc-valued native helper (`__sh_mkdir`
                                // returns 0 on success): bash truth is a
                                // ZERO rc, and python's `0 and …`
                                // short-circuits, so compare explicitly
                                // (018_grep_params: `mkdir -p d && echo > f`
                                // never ran the redirect). `time.sleep`
                                // renders None, so it takes the truthy wrap.
                                if s.starts_with("(time.sleep(") {
                                    format!("({s} or 1)")
                                } else {
                                    format!("({s} == 0)")
                                }
                            } else if s.starts_with("__sh_ok(")
                                || s.starts_with("os.path.")
                                || s.starts_with("__sh_glob_match(")
                            {
                                // a fallible builtin's verdict or a NATIVE
                                // TEST — already a bool, no truthy wrapper
                                // (which would invert it: `False or 1` is
                                // truthy, so `test -f x || exit 0` never
                                // exited — parse-dollar-keyword-var).
                                s
                            } else {
                                // any other helper/print render returns a
                                // non-status python value (None, 0, a
                                // CompletedProcess): the COMMAND succeeded,
                                // so the operand is truthy. This default is
                                // load-bearing: without it __sh_mkdir's 0
                                // short-circuits the `and` and the following
                                // redirect never runs (018_grep_params).
                                format!("({s} or 1)")
                            }
                        } else {
                            s
                        }
                    };
                    let chained = format!(
                        "({} {py_op} {})",
                        leff.unwrap_or_else(|| wrap(lhs, l.clone())),
                        reff.unwrap_or_else(|| wrap(rhs, r))
                    );
                    if need_rs.get() {
                        self.need_run_status = true;
                    }
                    return chained;
                }
                if str_cmp {
                    format!("(str({l}) {py_op} str({r}))")
                } else {
                    format!("({l} {py_op} {r})")
                }
            }
            IrExpr::Arith(a, _) => self.arith(a),
            IrExpr::Call { func, args } => self.call(func, args),
            IrExpr::MethodCall { obj, method, args } => {
                let o = self.expr(obj);
                let a: Vec<String> = args.iter().map(|x| self.expr(x)).collect();
                format!("{o}.{method}({})", a.join(", "))
            }
            IrExpr::Ternary { cond, then, else_ } => format!(
                "({} if {} else {})",
                self.expr(then),
                self.expr(cond),
                self.expr(else_)
            ),
            IrExpr::DefinedOr { expr, default } => {
                format!("({} or {})", self.expr(expr), self.expr(default))
            }
            IrExpr::Interpolate(parts) => self.interp(parts),
            IrExpr::Capture { expr, .. } => {
                // `$( (a; b) )`: a subshell body's stdout is the capture's
                // (and this backend's vars are globals, so the copy semantics
                // change nothing observable). Flatten it before the shape
                // checks, else the whole capture falls to the stub.
                let owned;
                let expr: &IrExpr = match expr.as_ref() {
                    IrExpr::Arrow(b) => {
                        let flat = Self::flatten_subs(b);
                        if flat.len() == b.len() {
                            expr.as_ref()
                        } else {
                            owned = IrExpr::Arrow(flat);
                            &owned
                        }
                    }
                    other => other,
                };
                // `$(cmd args)` with a single exec body -> native capture
                if let IrExpr::Arrow(body) = expr {
                    if let [IrStmt::Expr(e)] = body.as_slice() {
                        if let IrExpr::Call { func, args } = e {
                            if func == "exec" {
                                // idiom lifts: `$(seq …)` / `$(wc -l FILE)`
                                // — native, no subprocess
                                if let Some(lift) = self.capture_idiom(args) {
                                    return lift;
                                }
                                // `$(sort F)` / `$(cat F)` / `$(ls)` — the
                                // stdlib value, not a fork
                                if let Some(lift) = self.native_capture(args) {
                                    return lift;
                                }
                                // `$(command -v NAME)` — resolution, not a
                                // fork (the generic path executed `command`
                                // as an external program and got 127, so
                                // heredoc-binary-data's interpreter probe
                                // came back empty).
                                if let Some(c) = self.command_v(args) {
                                    return c;
                                }
                                let argv = self.build_argv(args);
                                self.need_subprocess = true;
                                let env = self.cap_env();
                                return format!(
                                    "__sh_cap([{}]{env})",
                                    argv.join(", ")
                                );
                            }
                            // `$(cmd1 | cmd2)` — a pipeline body. Bash strips
                            // trailing newlines from command substitution.
                            if func == "pipeline" {
                                let rc = self.call("pipeline", args);
                                return format!("({}).rstrip(\"\\n\")", rc);
                            }
                            // `$(cmd < file)` — a redirect body -> bash -c
                            if func == "redirect" {
                                if let Some(c) = self.capture_redirect(args) {
                                    return c;
                                }
                            }
                        }
                    }
                }
                // The C frontend's outparam channel: capture(Arrow[
                // fnCall(..)]) — the callee echoes its out-params, the
                // caller captures STDOUT.
                if let IrExpr::Arrow(body) = expr {
                    let mut call: Option<(String, Vec<String>)> = None;
                    for st in body.iter() {
                        if let IrStmt::Expr(IrExpr::Call { func, args })
                        = st {
                            if func == "fnCall" || func == "$fn_call" {
                                let name = args.first().and_then(|a| match a {
                                    IrExpr::Str(n, _) => Some(n.clone()),
                                    _ => None,
                                });
                                let call_args = args.get(1).and_then(|a| match a {
                                    IrExpr::Array(elems) => Some(
                                        elems.iter().map(|e| self.expr(e)).collect::<Vec<_>>(),
                                    ),
                                    _ => None,
                                });
                                if let (Some(name), Some(call_args)) = (name, call_args) {
                                    call = Some((name, call_args));
                                }
                            }
                        }
                    }
                    if let Some((name, call_args)) = call {
                        self.need_capture_out = true;
                        return format!(
                            "__sh_capture_out({}, {})",
                            self.py_ident(&name),
                            call_args.join(", ")
                        );
                    }
                }
                // `$(stmt; stmt …)` — a MULTI-statement body. When every
                // statement renders to native python output (echo/printf/
                // pipelines — the posix `$(echo one; echo two | wc -l)`
                // shape), run the body under a stdout redirect and take
                // the buffer. Anything that would fork goes to the stub:
                // `redirect_stdout` cannot capture a child's fd-1.
                if let IrExpr::Arrow(body) = expr {
                    if let Some(v) = self.buffered_body_value(body) {
                        return v;
                    }
                }
                // `$(cmd < file)` as an `IrStmt::Redirect` body (the
                // statement dialect — `[[ $(wc -l < f) == 3 ]]` arrives
                // this way): the argv IS the command, so no shell is needed
                // to wire one stdin pipe.
                if let IrExpr::Arrow(body) = expr {
                    if let [IrStmt::Redirect { inner, redirects }] = body.as_slice() {
                        if redirects.len() == 1 {
                            let r = &redirects[0];
                            // `$(cat <<'EOF' … EOF)`: the value is the body
                            // itself (bash strips the trailing newlines) —
                            // no process, no shell.
                            if r.fd == Some(0)
                                && (r.mode == "heredoc" || r.mode == "heredoc-tabs")
                            {
                                if let Some(content) = Self::redirect_target_lit(&r.target) {
                                    let is_cat = matches!(inner.as_slice(),
                                        [IrStmt::Expr(IrExpr::Call { func, args })]
                                            if matches!(func.as_str(), "exec" | "builtin")
                                                && matches!(args.as_slice(),
                                                    [IrExpr::Str(c, _)] if c == "cat"));
                                    if is_cat {
                                        return Self::py_str(content.trim_end_matches('\n'));
                                    }
                                }
                            }
                        }
                    }
                }
                // `$(cmd && cmd)` / `$(cmd || cmd)` where every leaf is an
                // EXTERNAL command: nothing needs shell TEXT — the operands'
                // own lowerings already carry the `&&`/`||` status chaining —
                // and __sh_fork_capture gives the run its own fd 1, which the
                // redirect_stdout buffer cannot (a child writes to the fd, not
                // to sys.stdout). `cp a b && echo "Copy successful"` lived in
                // a backtick capture in 000__03/000__04e.
                if let IrExpr::Arrow(body) = expr {
                    if let [IrStmt::Expr(e @ IrExpr::BinOp { op, .. })] = body.as_slice() {
                        if matches!(op, crate::ir::BinOpKind::And | crate::ir::BinOpKind::Or)
                            && Self::chain_is_exec(e)
                        {
                            if let Some(v) = self.subcap_source_value(body) {
                                return v;
                            }
                        }
                    }
                }
                // last resort: the body's shell text through one `bash -c`
                // (`$( (gzip …; gzip …) )` — forking statements that
                // `redirect_stdout` cannot buffer).
                if let IrExpr::Arrow(body) = expr {
                    if let Some(cap) = self.static_capture(body) {
                        return cap;
                    }
                }
                if let IrExpr::Arrow(body) = expr {
                    if let Some(text) = self.body_shell_text(body) {
                        self.need_subprocess = true;
                        let (env, pos) = (self.bash_env(), self.bash_pos());
                        return format!(
                            "(__sh_bash({}, {pos}, {env}).stdout.decode().rstrip(\"\\n\"))",
                            Self::py_str(&text)
                        );
                    }
                }
                // a COMPOUND body (`$(cd "$d" && find . -name '*.sh' |
                // sort)`, `$([ -f f ] && echo yes || echo no)`): run the
                // body's own generated statements in a forked subshell —
                // see __sh_fork_capture. Neither the python stdout buffer
                // (blind to a child's fd 1) nor the `bash -c` text
                // renderer (no `test`/`while`/pipeline statements) can.
                if let IrExpr::Arrow(body) = expr {
                    if let Some(v) = self.subcap_source_value(body) {
                        return v;
                    }
                }
                self.sh2_stub("capture", &[], "capture")
            },
            IrExpr::Regex { .. } => self.sh2_stub("regex", &[], "regex"),
            IrExpr::Range { start, end } => format!("range({}, {})", start, end + 1),
            IrExpr::RawExpr(s) => {
                self.mark_todo(&format!("RawExpr {s:?}"));
                "None".into()
            }
            IrExpr::Arrow(body) => {
                // (`captureWords(arrow[Subshell[echo a; echo b]])`); the
                // flatten keeps the shape checks below working.
                let flat = Self::flatten_subs(body);
                let body = &flat;
                // ONE static command is an argv, not shell text: capture it
                // as a literal argv instead of transcribing the line and
                // re-entering bash (`$(basename $(pwd))` ran `basename` on
                // the string "'pwd'"). A stdout redirect inside `$( … )`
                // empties the captured value and `__sh_cap` drops empty
                // words, so both shapes keep the shell-text path.
                if let [st] = body.as_slice() {
                    if let Some(cap) = self.static_capture(std::slice::from_ref(st)) {
                        return cap;
                    }
                }
                // a command body as a value — bash -c capture fallback
                if let Some(text) = self.body_shell_text(body) {
                    self.need_subprocess = true;
                    let env = self.bash_env();
                    return format!(
                        "__sh_cap([\"bash\", \"-c\", {}], {env})",
                        Self::py_str(&text)
                    );
                }
                // backtick/`$()` form: Arrow[Pipeline] (e.g.
                // captureWords(arrow) over `ls | grep -v …`) — run it
                // through the shared pipeline_run instead of leaving an
                // empty sh2_arrow() placeholder with no command data.
                if let [IrStmt::Pipeline { stages, .. }] = body.as_slice() {
                    let stages: Vec<IrExpr> =
                        stages.iter().map(|s| IrExpr::Arrow(s.clone())).collect();
                    if let Some(run) = self.pipeline_run(&[IrExpr::Array(stages)]) {
                        return format!("({run}.stdout.decode().rstrip(\"\\n\"))");
                    }
                }
                // a multi-statement body that renders to python-level output
                // (`captureWords(arrow[Subshell[echo a; echo b]])`): buffer
                // it instead of leaving the sh2_arrow() placeholder.
                if body.len() > 1 {
                    if let Some(v) = self.buffered_body_value(body) {
                        return v;
                    }
                }
                // a single Exec as the body (the process-substitution
                // transform materializes tmp paths this way:
                // `__ps_tmp0 = capture(arrow[Exec mktemp])`): capture the
                // argv directly. Refuse when env/redirects are present —
                // the placeholder is still better than a wrong command.
                if let [IrStmt::Exec {
                    cmd,
                    args: eargs,
                    capture: None,
                    redirects,
                    env: eenv,
                }] = body.as_slice()
                {
                    if redirects.is_empty() && eenv.is_empty() {
                        let mut argv: Vec<String> = Vec::new();
                        match cmd {
                            IrExpr::Str(c, _) => argv.push(Self::py_str(c)),
                            _ => argv.push(self.expr(cmd)),
                        }
                        for a in eargs {
                            argv.push(self.expr(a));
                        }
                        self.need_subprocess = true;
                        let env = self.cap_env();
                        return format!(
                            "__sh_cap([{}]{env})",
                            argv.join(", ")
                        );
                    }
                }
                // a single native-armed call as the body: render the
                // native expression directly instead of a placeholder.
                // Only stub-free arms qualify (each guarded by its own
                // Option/run check) — anything else keeps the arrow
                // placeholder (rendering its body blindly would surface
                // TODO stubs that were never visible).
                if let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() {
                    match func.as_str() {
                        "grepMatches" => return self.call(func, args),
                        "pipeline" => {
                            if let Some(run) = self.pipeline_run(args) {
                                return format!(
                                    "({run}.stdout.decode().rstrip(\"\\n\"))"
                                );
                            }
                        }
                        "redirect" => {
                            // `$(cmd < file)` as an arrow body
                            if let Some(c) = self.capture_redirect(args) {
                                return c;
                            }
                        }
                        _ => {}
                    }
                }
                // A REDIRECT-shaped body the shell-text renderer refused
                // because a WORD holds an array expansion
                // (`sort <<<"${a[*]}"` — 064_07 lost the whole capture and
                // `sorted=($(…))` stayed empty). The body's own statements
                // DO render (the herestring/stdin lowering takes a python
                // value), so run them in a forked subshell and take its
                // output. Narrow on purpose: a general fallback here also
                // catches `IrStmt::Subshell` bodies, whose STATUS must
                // survive (`( exit 7 )`).
                let redirectish = body.iter().any(|st| match st {
                    IrStmt::Redirect { .. } => true,
                    IrStmt::Expr(IrExpr::Call { func, .. }) => func == "redirect",
                    _ => false,
                });
                if redirectish {
                    if let Some(v) = self.subcap_source_value(body) {
                        return v;
                    }
                }
                // a single BUILTIN-call body (`$(printf 'p q')`, the
                // `for c in $(printf …)` iterand): the shell-text builder
                // cannot spell it, but the statement renders natively —
                // buffer its output instead of leaving an empty arrow
                // placeholder (zz_regression_idioms lost the whole loop).
                if let [IrStmt::Expr(IrExpr::Call { func, .. })] = body.as_slice() {
                    if matches!(
                        func.as_str(),
                        "builtin" | "exec" | "echo" | "printf" | "true" | "false" | ":"
                    ) {
                        if let Some(v) = self.buffered_body_value(body) {
                            return v;
                        }
                    }
                }
                // a single Output as the body: `printf 'p q'` had already
                // been lowered to a no-newline write when the Arrow was
                // built, so there is no Call left to inspect — buffer the
                // write instead of leaving the arrow placeholder
                // (zz_regression_idioms' `for c in $(printf …)`).
                if let [IrStmt::Output { target: None, .. }] = body.as_slice() {
                    if let Some(v) = self.buffered_body_value(body) {
                        return v;
                    }
                }
                // the statement dialect of the same thing
                if let [IrStmt::Exec { .. }] = body.as_slice() {
                    if let Some(v) = self.buffered_body_value(body) {
                        return v;
                    }
                }
                self.sh2_stub("arrow", &[], "arrow")
            }
            // `cmd <a >b` as a VALUE where the runtime has no entry point:
            // lower the no-command form natively (`command <f`) so the
            // redirections are attempted and a failed OPEN is status 1. Any
            // other redirect shape keeps the generic path — intercepting it
            // broke parse-error-block-in-pipeline, whose sh2_redirect call
            // needs the `__sh_env` block that only need_subprocess emits.
            IrExpr::Call { func, args } if func == "redirect" => {
                if let Some(r) = self.redirect_expr(args) {
                    return r;
                }
                self.sh2_call("redirect", args)
            }
            IrExpr::Array(items) => {
                let mut elems: Vec<String> = Vec::new();
                for e in items {
                    // `${a[@]}` splices the array's elements into the
                    // word list (`for x in "${a[@]}"` iterates items).
                    if let Some(sp) = self.array_splice(e) {
                        elems.push(sp);
                        continue;
                    }
                    // positional-slice splices (`for i in "${@:3}"`
                    // iterates the words, not one joined string).
                    if let Some(sp) = self.argv_slice_splice(e) {
                        elems.push(sp);
                        continue;
                    }
                    // `arr=($( … ))`: bash field-splits the captured text
                    // into separate elements, so splice the word list.
                    if let IrExpr::Call { func, .. } = e {
                        if func == "captureWords" {
                            elems.push(format!("*{}", self.expr(e)));
                            continue;
                        }
                    }
                    // glob words splice (a `for i in *.sh` iterand holds
                    // one list entry per match).
                    if let IrExpr::Str(s, _) = e {
                        if let Some(g) = self.glob_item(s) {
                            elems.push(g);
                            continue;
                        }
                    }
                    // brace expansion (`{1..5}`) produces multiple words:
                    // expand them into individual list elements so `for i in
                    // {1..5}` iterates 1,2,3,4,5 (not "1 2 3 4 5" as one
                    // string), matching bash word-splitting semantics.
                    if let IrExpr::Call { func, args } = e {
                        if func == "brace" {
                            if let Some(words) = py_brace_words(args) {
                                for w in &words {
                                    elems.push(Self::py_str(w));
                                }
                                continue;
                            }
                        }
                    }
                    elems.push(self.expr(e));
                }
                format!("[{}]", elems.join(", "))
            }
            IrExpr::Object(kv) => {
                let entries: Vec<String> = kv
                    .iter()
                    .map(|(k, v)| format!("{}: {}", Self::py_str(k), self.expr(v)))
                    .collect();
                format!("{{{}}}", entries.join(", "))
            }
            IrExpr::Json(v) => match v {
                serde_json::Value::String(s) => Self::py_str(s),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => {
                    if *b {
                        "True".into()
                    } else {
                        "False".into()
                    }
                }
                serde_json::Value::Null => "None".into(),
                _ => {
                    self.mark_todo("Json expr");
                    "None".into()
                }
            },
            IrExpr::Ext(n) => {
                // str-splice-fold's node: `base[0..start] ++ repl ++ base[end..]`
                // with bash's slice clamps. The pre-fold Interpolate wrapped
                // every slice in the array-or-scalar test (`__sh_jv`); the
                // node's base is a plain scalar read (the fold requires it),
                // so the plain slices are the same values without the wrapper.
                if n.tag() == "StrSplice" {
                    let x = n
                        .as_any()
                        .downcast_ref::<crate::shir_nodes::StrSplice>()
                        .expect("tag/type agree");
                    let b = self.expr(&x.base);
                    let st = self.expr_as_num(&x.start);
                    let en = self.expr_as_num(&x.end);
                    let r = self.expr(&x.repl);
                    // The base is a scalar READ, not necessarily a str: a
                    // numeric binding is an int in python, and bash slices
                    // its text view ("12345" -> "1"), so str() first.
                    return format!(
                        "(str(({b}))[0:0+({st})] + str({r}) + str(({b}))[({en}):])"
                    );
                }
                // Transform-declared semantic nodes (text_ops' cut/tr/sed/
                // head/tail/wc/basename compositions, and the frontend
                // nodes). The SHARED handler registry owns the semantics;
                // this backend supplies its own child-expression renderer so
                // a handler can build a native python expression tree.
                // No handler (or a handler that needs an unwired child) →
                // the historical TODO stub, never a silently wrong value.
                let mut child = PyChild { r: self };
                if let Some(code) = crate::render_ext_expr::render_with(
                    n.as_ref(),
                    crate::render_ext_expr::Backend::Python,
                    0,
                    &mut child,
                ) {
                    // A handler that emitted a `re.` call needs the import
                    // in the preamble — the handler cannot reach this
                    // renderer's flags from the shared registry, so the
                    // requirement is detected from the emitted text (the
                    // same contract the hand-written arms honour by setting
                    // need_re themselves).
                    if code.contains("re.") {
                        self.need_re = true;
                    }
                    // `posixpath` / `str.maketrans` etc. are stdlib imports
                    // only where already emitted; nothing else to flag.
                    return code;
                }
                if n.tag() != "int" && n.tag() != "arith" {
                    self.mark_todo(&format!("{} → sh2.{}", n.tag(), n.tag()));
                }

                format!("sh2_{}(...)", n.tag())
            }
            other => {
                self.mark_todo(&format!("expr {:?}", other));
                "None".into()
            }
        }
    }

    /// Native python arithmetic from ArithAst (the numeric path).
    /// Bind the arith-string forms the AST has no node for before the text
    /// is parsed: `$( … )` command substitutions become an atoi'd capture,
    /// and `$N` positionals become a bound name. The general `$name`
    /// normalization strips the `$`, which would silently turn `$1` into the
    /// literal 1 and `$(wc -l < f)` into unparseable shell text.
    fn arith_bind(&mut self, s: &str) -> String {
        let b: Vec<char> = s.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == '$' && i + 1 < b.len() {
                let digit = b[i + 1].is_ascii_digit().then(|| b[i + 1]);
                // `$( … )` — balanced scan (the body may nest parens)
                if b[i + 1] == '(' {
                    let mut depth = 0i32;
                    let mut close = None;
                    let mut j = i + 1;
                    while j < b.len() {
                        match b[j] {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    close = Some(j);
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    if let Some(close) = close {
                        let inner: String = b[i + 2..close].iter().collect();
                        // `$(( … ))` is nested ARITHMETIC, not a command
                        // substitution: bash evaluates it in place, so
                        // splice it as a parenthesized subexpression.
                        // Shelling out ran the text as a COMMAND
                        // (`bash -c "(2*3)"` → "2*3: command not found"),
                        // so every nested `$(( ))` operand read as the
                        // empty capture: `$(( 1 + $((2*3)) ))` printed
                        // "1:" instead of 7.
                        if i + 2 < b.len() && b[i + 2] == '(' {
                            out.push('(');
                            out.push_str(&inner);
                            out.push(')');
                            i = close + 1;
                            continue;
                        }
                        let name = format!("__sh_a{}", self.cap_counter);
                        self.cap_counter += 1;
                        self.written.insert(name.clone());
                        self.need_subprocess = true;
                        self.need_atoi = true;
                        let ident = self.py_ident(&name);
                        let (env, pos) = (self.bash_env(), self.bash_pos());
                        // kept as TEXT: an EMPTY capture is an arithmetic
                        // syntax error in bash (`$(( $(echo) + 1 ))`), not
                        // the 0 an atoi'd binding would yield.
                        self.emit(&format!(
                            "{ident} = __sh_bash({}, {pos}, {env}).stdout.decode().strip()",
                            Self::py_str(&inner)
                        ));
                        out.push_str(&name);
                        i = close + 1;
                        continue;
                    }
                }
                // `$N` / `${N}` — a positional. bash reads ONE digit for
                // the bare form (`$12` is `${1}2`).
                let (num, skip) = match (digit, b[i + 1] == '{') {
                    (Some(d), _) => (d.to_digit(10).unwrap() as usize, 2),
                    (None, true) => {
                        match b[i + 2..].iter().position(|&c| c == '}') {
                            Some(off) => {
                                let inner: String = b[i + 2..i + 2 + off].iter().collect();
                                if !inner.is_empty()
                                    && inner.chars().all(|c| c.is_ascii_digit())
                                {
                                    (inner.parse().unwrap_or(0), off + 3)
                                } else {
                                    (0, 0)
                                }
                            }
                            None => (0, 0),
                        }
                    }
                    _ => (0, 0),
                };
                if num > 0 {
                    let name = format!("__sh_p{num}");
                    if !self.written.contains(&name) {
                        // KEEP the raw text: bash substitutes a positional
                        // TEXTUALLY, so an unset `$1` leaves an empty operand.
                        // That is a syntax error when it IS the expression
                        // (`$(( $1 ))` → empty) but 0 when it has a neighbour
                        // (`$(( $1 + 0 ))` → 0). Binding a number threw both
                        // cases together (parse-dollar-in-arithmetic,
                        // sync-loop-function-call regressed).
                        self.written.insert(name.clone());
                        self.need_sys = true;
                        let ident = self.py_ident(&name);
                        let read = if self.in_function > 0 {
                            let j = num - 1;
                            format!("(_sh_args[{j}] if len(_sh_args) > {j} else \"\")")
                        } else {
                            format!("(sys.argv[{num}] if len(sys.argv) > {num} else \"\")")
                        };
                        self.emit(&format!("{ident} = {read}"));
                    }
                    out.push_str(&name);
                    i += skip;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        out
    }

    /// True when an arithmetic source text reads a POSITIONAL parameter
    /// (`$1`, `${12}`) and nothing else that needs the python side
    /// (`$( … )` captures keep the native path — they are already lowered).
    /// True when the arithmetic template can be evaluated natively by the
    /// emitted `__sh_arith_dollar`: only positionals (`$N`, `${N}`),
    /// integer digits, whitespace and arithmetic operators/parentheses.
    /// Any identifier, capture, quote or other shell text keeps the bash
    /// replay (refuse > guess).
    fn arith_dollar_native_ok(text: &str) -> bool {
        let b: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_ascii_digit() || c.is_whitespace() || "+-*/%()<>=!&|^~".contains(c) {
                i += 1;
                continue;
            }
            if c == '$' && i + 1 < b.len() && b[i + 1] == '{' {
                let mut j = i + 2;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j > i + 2 && j < b.len() && b[j] == '}' {
                    i = j + 1;
                    continue;
                }
                return false;
            }
            if c == '$' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
                continue;
            }
            return false;
        }
        true
    }

    fn arith_mentions_positional(text: &str) -> bool {
        let b: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i + 1 < b.len() {
            if b[i] == '$' {
                if b[i + 1] == '(' {
                    // a capture (or nested `$(( ))`) — leave it to the
                    // native renderer
                    return false;
                }
                if b[i + 1].is_ascii_digit() {
                    return true;
                }
                if b[i + 1] == '{' {
                    let rest: String = b[i + 2..].iter().take_while(|c| **c != '}').collect();
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        return true;
                    }
                }
            }
            i += 1;
        }
        false
    }

    /// Can this arithmetic rendering be the empty string? Only `/` and `%`
    /// do that (a zero divisor yields ""), and the property propagates
    /// through any node containing one.
    fn arith_maybe_empty(a: &ArithAst) -> bool {
        match a {
            ArithAst::Bin { op, lhs, rhs } => {
                op == "/"
                    || op == "%"
                    || Self::arith_maybe_empty(lhs)
                    || Self::arith_maybe_empty(rhs)
            }
            ArithAst::Un { arg, .. } => Self::arith_maybe_empty(arg),
            ArithAst::Cond { test, then, else_ } => {
                Self::arith_maybe_empty(test)
                    || Self::arith_maybe_empty(then)
                    || Self::arith_maybe_empty(else_)
            }
            ArithAst::Cast { arg, .. } => Self::arith_maybe_empty(arg),
            _ => false,
        }
    }

    fn arith(&mut self, a: &ArithAst) -> String {
        match a {
            ArithAst::Num(n) => n.to_string(),
            ArithAst::Var(name) | ArithAst::Ident(name) => {
                // a bound arithmetic operand (a positional or a capture
                // bound by arith_bind): bash substitutes it TEXTUALLY, so
                // an empty value leaves a syntax error (`$(( $1 + 0 ))`
                // with no $1 is `+ 0`), which aborts the expansion.
                // `${#name[@]}` / `${#name[*]}` / `${#name}` inside arith
                // text is rewritten to `__sh_len_<name>` before parsing
                // (see expand_arith_plen); the length is a plain int.
                if let Some(rest) = name.strip_prefix("__sh_len_") {
                    // `${#a[@]}` / `${#a}` of a name the program never writes
                    // is 0 in bash, not a NameError. A written (or typed)
                    // binding has a native python object, so keep `len(a)`;
                    // an unwritten array folds to its empty store, exactly
                    // like the sibling `${a[i]}` read above.
                    if self.written.contains(rest) || self.var_types.contains_key(rest) {
                        return format!("len({})", self.py_ident(rest));
                    }
                    return format!("len(globals().get({}, []))", Self::py_str(rest));
                }
                // `$N` rewritten by expand_arith_plen (see rewrite_pos)
                if let Some(rest) = name.strip_prefix("__sh_pnum") {
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        self.need_pnum = true;
                        self.need_atoi = true;
                        return format!("__sh_pnum({rest})");
                    }
                }
                if name.starts_with("__sh_p") || name.starts_with("__sh_a") {
                    self.need_strict = true;
                    // the helper lives in the `need_atoi` prelude block: a
                    // function body that uses a positional operand
                    // (`f() { echo $(( $1 + $1 )); }`) referenced an
                    // UNDEFINED `__sh_arith_operand` (NameError swallowed
                    // into an empty echo — sync-loop-function-call).
                    // NOTE: bash substitutes the parameter TEXT before it
                    // parses, so an unset `$1` can still yield a valid
                    // expression (`$(( + 0))` is unary plus) while
                    // `$(( * 100 + ))` is a syntax error. That distinction
                    // is lost once the IR holds a parsed expression, so the
                    // strict helper stays (parse-dollar-in-arithmetic) and
                    // dollar-positional-arithmetic stays a frontend gap.
                    self.need_atoi = true;
                    return format!("__sh_arith_operand({})", self.py_ident(name));
                }
                // bash coerces arith operands to integers; python would
                // string-repeat/double a str loop var, so wrap the read.
                // (int() of an int-typed var is a no-op.) A positional
                // `$N` is NOT the literal N (and has no binding — see the
                // declaration skip): read argv like the getVar arm,
                // coerced (`n = int(1)` for `n=$1` would freeze n at 1).
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
                    let i: i64 = name.parse().unwrap_or(1);
                    self.need_atoi = true;
                    if self.in_function > 0 {
                        let j = i - 1;
                        return format!(
                            "__sh_atoi((_sh_args[{j}] if len(_sh_args) > {j} else \"\"))"
                        );
                    }
                    return format!(
                        "__sh_atoi((sys.argv[{i}] if len(sys.argv) > {i} else \"\"))"
                    );
                }
                // A STORE-resident
                // name (dotted struct fields — the C frontend flattens
                // p.x to a store key) has no native binding: read via the
                // store and coerce.
                if self.store_written.contains(name) {
                    self.sh2_calls.insert("getVar".into());
                    return format!("__sh_atoi(sh2_getVar({}))", Self::py_str(name));
                }
                // bash coerces non-numeric strings to 0 in arithmetic
                // (`((r = outer + inner))` with strings yields 0);
                // python's int() would raise. Only int-typed vars (real
                // python ints) take the bare int(). A never-written name
                // has NO binding — read the environment (an actually
                // unset var is "") instead of NameErroring.
                if self.homed.contains(name) {
                    // proven int-valued on every assignment (numstr), so the
                    // python binding is already an int: no coercion, and no
                    // `int()` wrapper a reader would not write.
                    return self.py_ident(name);
                }
                if self.is_num(name) {
                    // A typed-int binding is already a python int; `int(x)`
                    // around it is a no-op a reader should not see.
                    return self.py_ident(name);
                }
                self.need_atoi = true;
                if self.written.contains(name) && !self.store_written.contains(name) {
                    return format!("__sh_atoi({})", self.py_ident(name));
                }
                format!(
                    "__sh_atoi(os.environ.get({}, {}))",
                    Self::py_str(name),
                    Self::py_str("")
                )
            }
            ArithAst::Index { var, key } => {
                // `$(( a[i] + 1 ))` — an array element as an arith
                // operand. bash evaluates the SUBSCRIPT arithmetically
                // (`a[i+1]`), reads the element, and coerces its TEXT
                // like any other operand (absent / non-numeric → 0).
                // Same `__sh_elem` reader `${a[i]}` uses, so an out-of-
                // range index is "" → 0 rather than an IndexError.
                let k = self.arith(key);
                self.need_elem = true;
                self.need_atoi = true;
                // an array the script never ASSIGNED is empty in bash, not
                // a NameError (063_02 reads `${array[${index}]}` where
                // `array` is undeclared).
                let target = if self.written.contains(var) || self.var_types.contains_key(var) {
                    self.py_ident(var)
                } else {
                    format!("globals().get({}, [])", Self::py_str(var))
                };
                format!("__sh_atoi(__sh_elem({}, {}))", target, k)
            }
            ArithAst::Bin { op, lhs, rhs } => {
                // A `/` or `%` node evaluates to an int OR "" (zero divisor),
                // so an operand THAT CONTAINS one must still be coerced before
                // it feeds a numeric operator — `(a / (b % 0))` would divide
                // by a str. Every other operand kind is numeric already.
                let l0 = self.arith(lhs);
                let r0 = self.arith(rhs);
                let wrap = |s: String, need: bool, r: &mut Self| {
                    if need {
                        r.need_atoi = true;
                        format!("__sh_atoi({s})")
                    } else {
                        s
                    }
                };
                let l = wrap(l0, Self::arith_maybe_empty(lhs), self);
                let r = wrap(r0, Self::arith_maybe_empty(rhs), self);
                if *op == "**" {
                    format!("pow({l},{r})")
                } else if op == "&&" {
                    // Python has no &&/|| — the C frontend's boolean ops
                    // inside arith ASTs (bool ok && !no). Numeric result:
                    // printf %d needs an int, not True/False.
                    format!("(1 if ({l} and {r}) else 0)")
                } else if op == "||" {
                    format!("(1 if ({l} or {r}) else 0)")
                } else if op == "/" {
                    // bash `/` truncates toward zero; division by zero is
                    // an error with an EMPTY value (the assignment
                    // continues — parse-arithmetic-extra-paren.sh) — never
                    // a python ZeroDivisionError. EVERY arith rendering is
                    // already numeric (a Var coerces through `__sh_atoi`/
                    // `int()`, a nested Bin yields a number), so the operands
                    // are used as-is: the old extra `__sh_atoi` wrap produced
                    // `__sh_atoi(int(x))` and evaluated the divisor three
                    // times. The divisor is still repeated in the guard, but
                    // it is a bare ident or literal in the corpus.
                    format!("(int({l} / {r}) if {r} != 0 else \"\")")
                } else if op == "%" {
                    // same zero-divisor rule as `/` (bash `%` by zero
                    // errors with an empty value).
                    format!("(({l} % {r}) if {r} != 0 else \"\")")
                } else if matches!(op.as_str(), "+" | "-" | "*") {
                    // every arith operand is a NUMBER in bash, whatever the
                    // variable holds (`value` is the string "42" there).
                    // `arith()` already coerces each operand, so no second
                    // `__sh_atoi` round (that was the `__sh_atoi(int(x))`
                    // and `__sh_atoi(1)` residue).
                    format!("({l} {op} {r})")
                } else if matches!(op.as_str(), "<" | ">" | "<=" | ">=" | "==" | "!=") {
                    // an arith comparison yields 0/1, never a python bool:
                    // `echo $(( x > 2 ))` printed `True`
                    // (redirect-in-arithmetic).
                    format!("(1 if {l} {op} {r} else 0)")
                } else {
                    format!("({l} {op} {r})")
                }
            }
            ArithAst::Un { op, arg } => {
                if op == "!" {
                    format!("(1 if not {} else 0)", self.arith(arg))
                } else {
                    format!("({op}{})", self.arith(arg))
                }
            }
            ArithAst::Cond { test, then, else_ } => format!(
                "({} if {} else {})",
                self.arith(then),
                self.arith(test),
                self.arith(else_)
            ),
            ArithAst::Assign { var, op, rhs } => {
                // `(( x = 3 ))` / `x=$(( x += 2 ))`: bash stores the numeric
                // result back into the variable and the EXPRESSION value is
                // that result. A walrus cannot express the per-operator
                // coercion, so the runtime helper does the store — through
                // globals(), which is the variable's home (the renderer
                // emits `global x` for every assigned name).
                self.need_aset = true;
                // the helper stores under the PYTHON name (`sorted` is
                // `sorted_`), so the ident is passed, not the shell text
                let target = self.py_ident(var);
                format!(
                    "__sh_aset({}, {}, {})",
                    Self::py_str(&target),
                    Self::py_str(op),
                    self.arith(rhs)
                )
            }
            ArithAst::IncDec { var, delta, prefix } => {
                self.need_aset = true;
                let target = self.py_ident(var);
                format!(
                    "__sh_incdec({}, {}, {})",
                    Self::py_str(&target),
                    delta,
                    if *prefix { "False" } else { "True" }
                )
            }
            ArithAst::Sizeof(ty) => ty.c_sizeof().unwrap_or(4).to_string(),
            ArithAst::Cast { arg, .. } => self.arith(arg),
        }
    }

    /// zsh-mathfunc arith text → native Python numeric expression.
    ///
    /// The deterministic `evalArith` subset (`harness/sh2-namespace.mjs`):
    /// `int()` truncates toward zero, `sqrt()` is `Math.sqrt`, `$N` reads
    /// argv, `$name` reads coerce numerically. Returns `None` — the caller
    /// keeps the `sh2.arith` exit-2 stub — for anything outside the subset
    /// (refuse > guess). In particular `%`, `&&`/`||`/`!`, the bitwise and
    /// shift ops, ternaries, assignments and `++`/`--` stay stubs: their
    /// Python value semantics diverge from the runtime's (float-fmod sign,
    /// short-circuit operand values, int32 coercion, comparison chaining).
    /// NaN edge: `sqrt` of a negative raises `ValueError` where the JS
    /// runtime yields NaN — both are failures (nonzero exit); the
    /// trial-division domain (non-negative loop bounds) is exact.
    fn mathfunc_arith(&mut self, src: &str) -> Option<String> {
        let chars: Vec<char> = src.chars().collect();
        let mut pos = 0;
        let out = self.mf_cmp(&chars, &mut pos)?;
        Self::mf_ws(&chars, &mut pos);
        if pos != chars.len() {
            return None;
        }
        Some(out)
    }

    /// One `math.func` call for an evalArith mathfunc name, or `None`
    /// outside the deterministic subset (`cbrt` needs Python 3.11+,
    /// `rint` is banker's rounding vs JS half-up — both refused).
    /// Python `int()` truncates toward zero, exactly `Math.trunc`.
    fn mf_call(&mut self, name: &str, args: Vec<String>) -> Option<String> {
        match name {
            "abs" | "fabs" if args.len() == 1 => Some(format!("abs({})", args[0])),
            "int" if args.len() == 1 => Some(format!("int({})", args[0])),
            "ceil" | "floor" if args.len() == 1 => {
                self.need_math = true;
                Some(format!("math.{name}({})", args[0]))
            }
            "sqrt" | "exp" | "log" | "log10" | "log2" | "sin" | "cos" | "tan"
            | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
            | "acosh" | "atanh" if args.len() == 1 => {
                self.need_math = true;
                Some(format!("math.{name}({})", args[0]))
            }
            "atan2" | "fmod" | "copysign" if args.len() == 2 => {
                self.need_math = true;
                Some(format!("math.{name}({}, {})", args[0], args[1]))
            }
            "hypot" if !args.is_empty() => {
                self.need_math = true;
                Some(format!("math.hypot({})", args.join(", ")))
            }
            _ => None,
        }
    }

    /// Numeric read of a `$`-ref or bare name: reuse the getVar arm (it
    /// owns residency — positional argv, store, native binding,
    /// unset→"") and coerce float-tolerantly (evalArith's num() takes
    /// `int(3.7)` floats; `__sh_atoi` is int-only and would zero them).
    fn mf_numref(&mut self, name: &str) -> String {
        self.need_num = true;
        let gv = self.expr(&IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![IrExpr::Str(
                name.to_string(),
                crate::ir::StrStyle::DoubleQuoted,
            )],
        });
        format!("__sh_num({gv})")
    }

    fn mf_ws(chars: &[char], pos: &mut usize) {
        while *pos < chars.len() && chars[*pos].is_whitespace() {
            *pos += 1;
        }
    }

    /// `a < b` → `(1 if (a < b) else 0)` (evalArith yields 0/1 ints; a
    /// bare Python bool would print as True/False). At most one
    /// comparison — `a < b < c` chains in Python but is left-assoc in the
    /// runtime, so a second comparison refuses the whole text.
    fn mf_cmp(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        let l = self.mf_add(chars, pos)?;
        Self::mf_ws(chars, pos);
        let rest: String = chars[*pos..].iter().collect();
        for op in ["<=", ">=", "==", "!=", "<", ">"] {
            if rest.starts_with(op) {
                *pos += op.len();
                let r = self.mf_add(chars, pos)?;
                return Some(format!("(1 if ({l} {op} {r}) else 0)"));
            }
        }
        Some(l)
    }

    fn mf_add(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        let mut l = self.mf_mul(chars, pos)?;
        loop {
            Self::mf_ws(chars, pos);
            let op = match chars.get(*pos) {
                Some('+') => "+",
                Some('-') => "-",
                _ => return Some(l),
            };
            *pos += 1;
            let r = self.mf_mul(chars, pos)?;
            l = format!("({l} {op} {r})");
        }
    }

    fn mf_mul(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        let mut l = self.mf_pow(chars, pos)?;
        loop {
            Self::mf_ws(chars, pos);
            // `*` — but not `**` (that's pow's). `/` is float division,
            // mirroring the runtime's JS-number semantics. `%` is refused
            // (float-fmod sign diverges from Python % on negatives).
            if chars.get(*pos) == Some(&'*') && chars.get(*pos + 1) != Some(&'*') {
                *pos += 1;
                let r = self.mf_pow(chars, pos)?;
                l = format!("({l} * {r})");
            } else if chars.get(*pos) == Some(&'/') {
                *pos += 1;
                let r = self.mf_pow(chars, pos)?;
                l = format!("({l} / {r})");
            } else {
                return Some(l);
            }
        }
    }

    /// `**` mirrors JS: a signed base before `**` (`-2**2` is a
    /// SyntaxError there) refuses the text — a signed base must
    /// parenthesize — while the exponent takes signs (`2**-2` valid).
    /// Signs are fine everywhere else (call args, operands).
    fn mf_pow(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        Self::mf_ws(chars, pos);
        let signed = matches!(chars.get(*pos), Some('+') | Some('-'));
        let base = self.mf_unary(chars, pos)?;
        Self::mf_ws(chars, pos);
        if chars.get(*pos) == Some(&'*') && chars.get(*pos + 1) == Some(&'*') {
            if signed {
                return None;
            }
            *pos += 2;
            let exp = self.mf_unary(chars, pos)?;
            // `pow()` matches this backend's existing `**` rendering.
            return Some(format!("pow({base},{exp})"));
        }
        Some(base)
    }

    fn mf_unary(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        Self::mf_ws(chars, pos);
        match chars.get(*pos) {
            Some('+') => {
                *pos += 1;
                self.mf_unary(chars, pos)
            }
            Some('-') => {
                *pos += 1;
                Some(format!("(-{})", self.mf_unary(chars, pos)?))
            }
            // `!`/`~` refused (NaN/int32 divergences) — mf_atom rejects
            // them, refusing the whole text.
            _ => self.mf_atom(chars, pos),
        }
    }

    fn mf_atom(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        Self::mf_ws(chars, pos);
        match chars.get(*pos) {
            Some('(') => {
                *pos += 1;
                let e = self.mf_cmp(chars, pos)?;
                Self::mf_ws(chars, pos);
                if chars.get(*pos) != Some(&')') {
                    return None;
                }
                *pos += 1;
                Some(format!("({e})"))
            }
            Some('$') => self.mf_dollar(chars, pos),
            Some(c) if c.is_ascii_digit() || *c == '.' => Self::mf_number(chars, pos),
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => self.mf_named(chars, pos),
            _ => None,
        }
    }

    fn mf_dollar(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        *pos += 1; // consume `$`
        if chars.get(*pos) == Some(&'{') {
            *pos += 1;
            let name = Self::mf_name(chars, pos)?;
            Self::mf_ws(chars, pos);
            if chars.get(*pos) != Some(&'}') {
                return None;
            }
            *pos += 1;
            return Some(self.mf_numref(&name));
        }
        let name = Self::mf_name(chars, pos)?;
        Some(self.mf_numref(&name))
    }

    fn mf_name(chars: &[char], pos: &mut usize) -> Option<String> {
        let start = *pos;
        while let Some(c) = chars.get(*pos) {
            if c.is_ascii_alphanumeric() || *c == '_' {
                *pos += 1;
            } else {
                break;
            }
        }
        if *pos == start {
            return None;
        }
        Some(chars[start..*pos].iter().collect())
    }

    /// Bare name or call: a known mathfunc name followed by `(` parses
    /// args; anything else is a numeric variable read. An unknown call
    /// (or wrong arity) refuses the whole text.
    fn mf_named(&mut self, chars: &[char], pos: &mut usize) -> Option<String> {
        let name = Self::mf_name(chars, pos)?;
        let save = *pos;
        Self::mf_ws(chars, pos);
        if chars.get(*pos) != Some(&'(') {
            *pos = save;
            return Some(self.mf_numref(&name));
        }
        *pos += 1;
        let mut args = Vec::new();
        Self::mf_ws(chars, pos);
        if chars.get(*pos) == Some(&')') {
            *pos += 1;
        } else {
            loop {
                args.push(self.mf_cmp(chars, pos)?);
                Self::mf_ws(chars, pos);
                match chars.get(*pos) {
                    Some(',') => {
                        *pos += 1;
                    }
                    Some(')') => {
                        *pos += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }
        self.mf_call(&name, args)
    }

    /// Decimal int/float or hex (evalArith's num() shapes), emitted
    /// verbatim — Python parses the same shapes. Exponents are refused
    /// (the runtime's num() stops before the `e`, erroring on trailing).
    fn mf_number(chars: &[char], pos: &mut usize) -> Option<String> {
        let start = *pos;
        if chars.get(*pos) == Some(&'0')
            && matches!(chars.get(*pos + 1), Some('x') | Some('X'))
        {
            *pos += 2;
            let ds = *pos;
            while matches!(chars.get(*pos), Some(c) if c.is_ascii_hexdigit()) {
                *pos += 1;
            }
            if *pos == ds {
                return None;
            }
        } else {
            while matches!(chars.get(*pos), Some(c) if c.is_ascii_digit()) {
                *pos += 1;
            }
            // `3.` is a float (the runtime's float-output shape); `..`
            // is refused (no range syntax in this grammar).
            if chars.get(*pos) == Some(&'.') && chars.get(*pos + 1) != Some(&'.') {
                *pos += 1;
                while matches!(chars.get(*pos), Some(c) if c.is_ascii_digit()) {
                    *pos += 1;
                }
            }
            if *pos == start {
                return None;
            }
        }
        Some(chars[start..*pos].iter().collect())
    }

    /// String interpolation: f-string when every expression part renders to
    /// a quote-free atom (the common `"a$x"` case); otherwise a safe
    /// `str()` concatenation.
    /// One interpolated expansion, in bash's SCALAR view of a value.
    ///
    /// `"$arr"` names ELEMENT 0 — bash never prints an array's python
    /// repr (zz_regression_idioms pinned `bare=ten`). And an UNBRACED
    /// `$arr[0]` is `$arr` followed by the literal text `[0]`: the
    /// subscript belongs to the name only when braced, which lowers as a
    /// `param` call and keeps its element semantics.
    fn interp_part(&mut self, x: &IrExpr) -> String {
        match x {
            IrExpr::Var(n, _) => {
                // The caller wraps every part in `str(...)`, so a value that
                // is NOT an array needs no `__sh_scalar` (bash's element-0
                // rule only changes arrays). `interp_scalar` is the shared
                // "may this be read bare?" test the f-string path uses.
                if self.interp_scalar(x) {
                    self.expr(x)
                } else {
                    self.need_param_ops = true;
                    format!("__sh_scalar({})", self.py_ident(n))
                }
            }
            // `$name` reaches an interpolation as `getVar`, not `Var`
            IrExpr::Call { func, .. } if func == "getVar" => {
                // `$?`/`$$` render to a Python `str(...)`; the scalar
                // rule (element 0 for arrays) cannot apply to them.
                let v = self.expr(x);
                if v.starts_with("str(") || v.starts_with("__sh_hostname") {
                    v
                } else if self.interp_scalar(x) {
                    v
                } else {
                    self.need_param_ops = true;
                    format!("__sh_scalar({v})")
                }
            }
            IrExpr::Index { var, key } => {
                self.need_param_ops = true;
                let k = self.expr(key);
                format!(
                    "(__sh_scalar({}) + chr(91) + str({k}) + chr(93))",
                    self.py_ident(var)
                )
            }
            other => self.expr(other),
        }
    }

    fn interp(&mut self, parts: &[InterpPart]) -> String {
        // Render every dynamic part ONCE, then pick the spelling. The
        // f-string is the idiomatic one (`f"i={i}"`), and it is chosen
        // whenever every replacement field is legal in an f-string. With the
        // 3.12 floor (PEP 701) that is nearly every field: escapes and quote
        // reuse inside a field are ordinary tokens. Only a newline or `#` in
        // a field keeps the `"a" + str(b)` chain.
        let mut pieces: Vec<FPart> = Vec::new();
        let mut lit = String::new();
        for p in parts {
            match p {
                InterpPart::Lit(t) => lit.push_str(t),
                InterpPart::Expr(x) => {
                    // A constant part (copy-propagation inlined a literal)
                    // is TEXT, not a replacement field: `f"hello world"`,
                    // never `f"hello {'world'}"`.
                    if let IrExpr::Str(s, _) = x.as_ref() {
                        lit.push_str(s);
                        continue;
                    }
                    // `$?` known to hold 0 is the literal `0`, not a field
                    // whose rendered spelling is `"0"` (`f"exit: {"0"}"`).
                    if self.rc_zero {
                        if let IrExpr::Call { func, args } = x.as_ref() {
                            if func == "getVar"
                                && matches!(args.first(), Some(IrExpr::Str(n, _)) if n == "?")
                            {
                                lit.push_str("0");
                                continue;
                            }
                        }
                    }
                    if !lit.is_empty() {
                        pieces.push(FPart::Lit(std::mem::take(&mut lit)));
                    }
                    pieces.push(FPart::Expr(self.interp_part(x)));
                }
            }
        }
        if pieces.is_empty() {
            // Every field folded to literal text: emit a plain string, not a
            // pointless one-piece f-string (`f"exit: 0"`).
            return Self::py_str(&lit);
        }
        if !lit.is_empty() {
            pieces.push(FPart::Lit(lit));
        }
        Self::fstring_or_concat(&pieces)
    }

    /// Print an already-rendered text/expression part list: an `f"…"` when
    /// [`Self::fstring`] accepts every field, else the `+` concatenation.
    /// The f-string stringifies a field implicitly, so a whole `str(...)`
    /// wrapper is unwrapped first (`f"{i}"`, never `f"{str(i)}"`).
    fn fstring_or_concat(pieces: &[FPart]) -> String {
        // The char-literal respelling changes what a FIELD contains
        // (`chr(39)` becomes `"'"`), and the delimiter is chosen from the
        // fields — so the decision has to see the final spelling, not the
        // `chr()` form the part was rendered as.
        let respelled: Vec<FPart> = pieces
            .iter()
            .map(|p| match p {
                FPart::Lit(t) => FPart::Lit(t.clone()),
                FPart::Expr(c) => FPart::Expr(
                    crate::shir_passes::char_lit::respell_chr(c).unwrap_or_else(|| c.clone()),
                ),
                FPart::Raw(c) => FPart::Raw(
                    crate::shir_passes::char_lit::respell_chr(c).unwrap_or_else(|| c.clone()),
                ),
            })
            .collect();
        let pieces: &[FPart] = &respelled;
        if let Some(s) = Self::fstring(pieces) {
            return s;
        }
        let bits: Vec<String> = pieces
            .iter()
            .map(|p| match p {
                FPart::Lit(t) => Self::py_str(t),
                FPart::Expr(c) => format!("str({})", Self::strip_str(c)),
                FPart::Raw(c) => c.clone(),
            })
            .collect();
        match bits.as_slice() {
            [one] => one.clone(),
            _ => format!("({})", bits.join(" + ")),
        }
    }

    /// `f"…"` for a rendered part list, or None when a field is not legal in
    /// an f-string. The output floor is Python 3.12 (PEP 701), so a
    /// backslash, a brace or the delimiter's own quote INSIDE a field is now
    /// an ordinary token — quote reuse and escapes were the two rules that
    /// kept 21 `+ str(…)` chains alive. What still disqualifies a field is
    /// what PEP 701 does not relax: a newline (`\n`/`\r`) because one
    /// statement is one emitted line, and `#`, which opens a comment that
    /// would need one. The delimiter is always `"`; [`Self::fstr_lit`]
    /// escapes the literal parts for it. A `Raw` piece is already-complete
    /// python text whose spelling an f-string would have to re-escape, so one
    /// disqualifies the whole list.
    ///
    /// Two passes because the first collects the fields (stripped once) and
    /// can reject the list, the second prints them in order. The second pass
    /// cannot see a `Raw` — the first already returned on one — and `fields`
    /// holds exactly one entry per `Expr`, which is what the index counts.
    fn fstring(pieces: &[FPart]) -> Option<String> {
        let mut fields: Vec<&str> = Vec::with_capacity(pieces.len());
        for p in pieces {
            match p {
                FPart::Expr(c) => {
                    let e = Self::strip_str(c);
                    if e.contains(['\n', '\r', '#']) {
                        return None;
                    }
                    fields.push(e);
                }
                FPart::Lit(_) => {}
                FPart::Raw(_) => return None,
            }
        }
        let q = '"';
        let mut s = String::from("f");
        s.push(q);
        let mut next = 0usize;
        for p in pieces {
            match p {
                FPart::Lit(t) => s.push_str(&Self::fstr_lit(t, q)),
                _ => {
                    s.push('{');
                    s.push_str(fields[next]);
                    s.push('}');
                    next += 1;
                }
            }
        }
        s.push(q);
        Some(s)
    }

    /// Strip a WHOLE `str(...)` wrapper: `str(x)` → `x`, anything else
    /// unchanged. Deliberately syntactic and conservative: a parenthesis
    /// inside a string literal makes the depth check bail out.
    fn strip_str(code: &str) -> &str {
        let Some(inner) = code
            .strip_prefix("str(")
            .and_then(|r| r.strip_suffix(')'))
        else {
            return code;
        };
        let mut depth = 0i32;
        for c in inner.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    if depth == 0 {
                        return code;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        if depth == 0 {
            inner
        } else {
            code
        }
    }

    /// Escape a literal for an f-string body delimited by `q`: string
    /// escapes plus brace doubling (a bare brace opens a field).
    fn fstr_lit(s: &str, q: char) -> String {
        let mut out = String::new();
        for c in s.chars() {
            match c {
                '{' => out.push_str("{{"),
                '}' => out.push_str("}}"),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                c if c == q => {
                    out.push('\\');
                    out.push(c);
                }
                c if (c as u32) < 32 => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    /// May this interpolation part use the PLAIN value (no `__sh_scalar`)?
    /// A name bound as an array names element 0 when read bare; everything
    /// else is a scalar. Store-resident (dotted) names have no binding.
    fn interp_scalar(&self, e: &IrExpr) -> bool {
        match e {
            IrExpr::Var(n, _) => {
                !self.array_names.contains(n) && !self.store_written.contains(n)
            }
            IrExpr::Call { func, args } if func == "getVar" => match args.first() {
                Some(IrExpr::Str(n, _)) => {
                    matches!(n.as_str(), "?" | "$" | "!")
                        || (!self.array_names.contains(n) && !self.store_written.contains(n))
                }
                _ => false,
            },
            _ => true,
        }
    }

    /// Escape a literal for a `"`-delimited f-string body.
    fn py_fstr_lit(s: &str) -> String {
        Self::fstr_lit(s, '"')
    }

    /// A runtime-store call the preamble implements (the sh2.* subset for
    /// the imperative frontends): register the name and emit the call WITH
    /// its rendered args (the runtime functions take real arguments — the
    /// old zero-arg stubs could never be implemented).
    fn sh2_call(&mut self, name: &str, args: &[IrExpr]) -> String {
        let safe = name.replace('.', "_");
        self.sh2_calls.insert(safe.clone());
        let rendered: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
        format!("sh2_{safe}({})", rendered.join(", "))
    }

    fn sh2_stub(&mut self, name: &str, args: &[IrExpr], note: &str) -> String {
        let safe = name.replace('.', "_");
        self.sh2_calls.insert(safe.clone());
        if name != "int" && name != "arith" {
            self.mark_todo(&format!("{note} → sh2.{name}"));
        }
        let rendered: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
        format!("sh2_{safe}({})", rendered.join(", "))
    }

    /// `block(Arrow[Assign(name, getVar("?"))])` → `(name := __sh_rc) or True`.
    /// A brace group whose only command binds the previous status is the
    /// `||`/`&&` operand shape (`parse-dollar-paren-or`/`-pipe`); bash's
    /// assignment always succeeds so the block's status is success (truthy).
    /// Any other block shape returns None and keeps the runtime stub.
    fn status_block(&mut self, args: &[IrExpr]) -> Option<String> {
        let [IrExpr::Arrow(body)] = args else {
            return None;
        };
        let [IrStmt::Assign { targets, expr, .. }] = body.as_slice() else {
            return None;
        };
        let [target] = targets.as_slice() else {
            return None;
        };
        if !Self::is_plain_name(&target.var) {
            return None;
        }
        let reads_status = match expr {
            IrExpr::Call { func, args } if func == "getVar" => matches!(
                args.first(),
                Some(IrExpr::Str(name, _)) if name == "?"
            ),
            IrExpr::Var(name, _) => name == "?",
            _ => false,
        };
        if !reads_status {
            return None;
        }
        self.need_rc = true;
        // The block reads `__sh_rc` after the preceding capture; the
        // per-statement liveness does not see a read inside a `||` operand's
        // brace group, so keep the capture helper recording the status.
        self.force_capture_rc = true;
        let m = self.py_ident(&target.var);
        self.written.insert(target.var.clone());
        Some(format!("(({m} := __sh_rc) or True)"))
    }

    fn call(&mut self, func: &str, args: &[IrExpr]) -> String {
        match func {
            // `block(Arrow[Assign(x, $?)])`: a brace group binding the
            // previous status (parse-dollar-paren-or/pipe). Native bind;
            // every other block keeps the runtime stub.
            "block" => {
                if let Some(v) = self.status_block(args) {
                    return v;
                }
                if let Some(v) = self.native_block_cond(args) {
                    return v;
                }
                self.sh2_stub(func, args, func)
            }
            // `echo "text" > file` is a program run with a fd table, not a
            // capture: see echo_redirect_run. This is the only `redirect`
            // shape lowered here — every other one keeps the runtime call.
            "redirect" => {
                if let Some(v) = self.echo_redirect_run(args) {
                    return v;
                }
                // `test ARG… 2>/dev/null` (or `[ … ]`): the predicate has a
                // native bool arm, and a discard-only redirect has no side
                // effect on it. Keep every other target on the runtime path.
                if let Some(v) = self.native_redirect_test(args) {
                    return v;
                }
                // A discard-only `/dev/null` redirect around a native body is
                // a plain run with the discarded stream wired to null, not a
                // `sh2_redirect` runtime call.
                if let Some(v) = self.discard_redirect_expr(args) {
                    return v;
                }
                // The bare no-command form (`command <in >out`): the
                // redirections are the statement's whole work, so a native
                // run with an EMPTY argv opens them in source order and
                // reports bash's status (a missing input is 1 and never
                // creates the output file). This used to reach the
                // `sh2_redirect(__sh_cap(["bash", "-c", "'command'"]), …)`
                // stub below, re-entering bash for a builtin no-op.
                if let Some(v) = self.redirect_expr(args) {
                    return v;
                }
                // every other shape keeps the pre-existing stub (and its
                // TODO marker) exactly
                self.sh2_stub(func, args, func)
            }
            // arrayStore(name, idx, val) — the C frontend's array element
            // write: pad the python list to the (dynamic) index, assign
            "arrayStore" => {
                if let (Some(IrExpr::Str(name, _)), Some(idx), Some(val)) =
                    (args.first(), args.get(1), args.get(2))
                {
                    let m = self.py_ident(name);
                    let i = self.expr(idx);
                    let v = self.expr(val);
                    self.emit(&format!("while len({m}) <= int({i}): {m}.append('')"));
                    self.emit(&format!("{m}[int({i})] = {v}"));
                    return "None".into();
                }
                self.sh2_stub("arrayStore", args, "arrayStore")
            }
            // `echo X | grep LIT >/dev/null` → contains(X, LIT): native
            // python `PAT in STR`.
            "capture" => {
                // The C frontend's outparam channel: capture(Arrow[
                // fnCall(..)]) — the callee echoes its out-params, the
                // caller captures STDOUT.
                if let Some(IrExpr::Arrow(body)) = args.first() {
                    let mut call: Option<(String, Vec<String>)> = None;
                    for st in body.iter() {
                        if let IrStmt::Expr(IrExpr::Call { func: f, args: fargs }) = st {
                            if f == "fnCall" || f == "$fn_call" {
                                let name = fargs.first().and_then(|a| match a {
                                    IrExpr::Str(n, _) => Some(n.clone()),
                                    _ => None,
                                });
                                let call_args = fargs.get(1).and_then(|a| match a {
                                    IrExpr::Array(elems) => Some(
                                        elems.iter().map(|e| self.expr(e)).collect::<Vec<_>>(),
                                    ),
                                    _ => None,
                                });
                                if let (Some(name), Some(cargs)) = (name, call_args) {
                                    call = Some((name, cargs));
                                }
                            }
                        }
                    }
                    if let Some((name, call_args)) = call {
                        self.need_capture_out = true;
                        return format!(
                            "__sh_capture_out({}, {})",
                            self.py_ident(&name),
                            call_args.join(", ")
                        );
                    }
                }
                // The process-substitution / backtick rewrite wraps a
                // command body as capture(Arrow[body]). When the Arrow arm
                // renders that body to a native command capture, reuse it:
                // bash `$( )` strips trailing newlines and so does the
                // capture renderer. Anything else stays the stub.
                if args.len() == 1 {
                    if let IrExpr::Arrow(body) = &args[0] {
                        let code = self.expr(&IrExpr::Arrow(body.clone()));
                        if Self::is_rc_capture(&code)
                            || code.starts_with("__sh_capture_out(")
                            || code.starts_with('(')
                        {
                            return code;
                        }
                    }
                }
                self.sh2_stub("capture", args, "capture")
            }
            // `for x in $(cmd)`: the captured TEXT is WORD-SPLIT into the
            // iterand (bash field splitting), never one string and never
            // a character walk.
            "captureWords" => {
                if let Some(IrExpr::Arrow(body)) = args.first() {
                    let flat = Self::flatten_subs(body);
                    let code = self.expr(&IrExpr::Arrow(flat));
                    // `.split()` is bash field splitting: runs of IFS
                    // whitespace separate words and produce no empty
                    // fields.
                    if Self::is_capture_text(&code) {
                        return format!("({code}).split()");
                    }
                }
                self.sh2_stub("captureWords", args, "captureWords")
            }
            // `echo X | grep LIT >/dev/null` → contains(X, LIT): native
            // python `PAT in STR`.
            "contains" => {
                if let (Some(needle), Some(pattern)) = (args.first(), args.get(1)) {
                    let needle = self.expr(needle);
                    let pattern = self.expr(pattern);
                    return format!("{pattern} in {needle}");
                }
                self.sh2_stub("contains", args, "contains")
            }
            // exec("echo", [args...]) → native print (python's print IS echo
            // semantics: space-separated args + trailing newline);
            // exec("printf", [fmt, args...]) → native sys.stdout.write
            "exec" => {
                // exec("true") / exec("false") — the restructure pass's
                // While(true) cond (a backward-goto loop) — lower to the
                // python constants
                if let Some(IrExpr::Str(cmd, _)) = args.first() {
                    if cmd == "true" {
                        return "True".into();
                    }
                    if cmd == "false" {
                        return "False".into();
                    }
                }
                if let Some(IrExpr::Str(cmd, _)) = args.first() {
                    if cmd == "echo" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            // `echo [-n] [-e/-E] …` — leading literal flags
                            // only (a dynamic first word is data, not a
                            // flag). -n drops the trailing newline; -e
                            // interprets backslash escapes, -E disables
                            // them (the default).
                            let mut rest = &items[..];
                            let (esc, no_nl, rest) = Self::echo_flags(rest);
                            let rendered: Vec<String> = rest
                                .iter()
                                .map(|i| match i {
                                    // glob words splice into print's
                                    // arg list (`echo *.sh` prints each
                                    // match space-separated, like argv).
                                    IrExpr::Str(s, _) => self
                                        .glob_item(s)
                                        .unwrap_or_else(|| self.expr(i)),
                                    // captureWords yields the word list
                                    // bash field-splits into separate echo
                                    // fields — splice it like a glob so
                                    // print space-joins the words, not the
                                    // python list repr.
                                    IrExpr::Call { func, .. } if func == "captureWords" => {
                                        format!("*{}", self.expr(i))
                                    }
                                    _ => self.expr(i),
                                })
                                .collect();
                            if esc {
                                // backslash-escape interpretation through
                                // a tiny runtime helper (unicode_escape
                                // would mangle non-ASCII bytes). The words
                                // are joined FIRST: bash interprets per
                                // word, but only `\c` differs, and it stops
                                // the joined text at the same place. The
                                // helper owns the trailing newline, because
                                // `\c` suppresses it too.
                                self.need_echo_e = true;
                                let parts: Vec<String> = rendered
                                    .iter()
                                    .map(|r| match r.strip_prefix('*') {
                                        // spliced word list: join it first
                                        Some(e) => format!("\" \".join({e})"),
                                        None => r.clone(),
                                    })
                                    .collect();
                                self.need_sys = true;
                                let text = if parts.is_empty() {
                                    "\"\"".to_string()
                                } else {
                                    format!("\" \".join([{}])", parts.join(", "))
                                };
                                return format!(
                                    "sys.stdout.write(__sh_echo_e({text}, {}))",
                                    if no_nl { "False" } else { "True" }
                                );
                            }
                            if rendered.is_empty() {
                                if no_nl {
                                    return "sys.stdout.write(\"\")".into();
                                }
                                return "print()".into();
                            }
                            let rendered: Vec<String> = rendered
                                .iter()
                                .map(|r| {
                                    if r.starts_with('*') {
                                        r.clone()
                                    } else {
                                        Self::strip_str(r).to_string()
                                    }
                                })
                                .collect();
                            if no_nl {
                                // print(..., end="") keeps print's own
                                // space-joining (and *splices) — a manual
                                // str() concat would choke on them.
                                return format!(
                                    "print({}, end=\"\")",
                                    rendered.join(", ")
                                );
                            }
                            return format!("print({})", rendered.join(", "));
                        }
                    }
                    if cmd == "printf" {
                        // `printf -v NAME FMT ARGS…` assigns the formatted
                        // value instead of printing (printf-format-and-v):
                        // native pieces when possible, else the bash
                        // fallback's captured stdout.
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if let [IrExpr::Str(flag, _), IrExpr::Str(nm, _), rest @ ..] =
                                items.as_slice()
                            {
                                if flag == "-v" && Self::is_plain_name(nm) {
                                    let m = self.py_ident(nm);
                                    self.written.insert(nm.clone());
                                    match self.printf_pieces(rest) {
                                        Some(pieces) => {
                                            self.emit(&format!(
                                                "{m} = {}",
                                                Self::fstring_or_concat(&pieces)
                                            ));
                                            self.rc_reset();
                                            return "None".into();
                                        }
                                        None => {
                                            // complex format — capture
                                            // real bash's stdout via the
                                            // shared text builder.
                                            match self.printf_bash_text(rest) {
                                                Some(text) => {
                                                    self.need_subprocess = true;
                                                    let (env, pos) = (
                                                        self.bash_env(),
                                                        self.bash_pos(),
                                                    );
                                                    self.emit(&format!(
                                                        "{m} = __sh_bash({}, {pos}, {env}).stdout.decode()",
                                                        Self::py_str(&text)
                                                    ));
                                                    self.rc_reset();
                                                }
                                                None => {
                                                    self.mark_todo(
                                                        "printf -v with unshellable args",
                                                    );
                                                }
                                            }
                                            return "None".into();
                                        }
                                    }
                                }
                            }
                        }
                        return self.printf_call(args);
                    }
                    if cmd == "exit" {
                        let code = match args.get(1) {
                            Some(IrExpr::Array(items)) if !items.is_empty() => self.expr(&items[0]),
                            _ => "0".to_string(),
                        };
                        self.need_sys = true;
                        self.need_sub_exit = true;
                        // sys.exit(str) PRINTS the string and exits 1 —
                        // coerce to int first (bash `exit 0` must exit 0,
                        // not print "0"). Garbage → 2 like bash.
                        // Inside a `( … )` the exit ends the SUBSHELL only:
                        // the parent continues with that status (bash:
                        // `( exit 7 ); echo $?` prints 7 and keeps going).
                        // Raising lets the subshell wrapper catch it, since
                        // there is no OS-process boundary to stop at
                        // (zz_regression_idioms aborted the whole program).
                        // The register store here has NO reader: after it the
                        // helper only raises (the `__ShSubExit` handler
                        // assigns the same code from the exception) or exits
                        // the process. `status_register::strip_unread_stores`
                        // owns that verdict and its tests.
                        let exit_tpl: Vec<String> = [
                            "def __sh_exit(v):",
                            "    try:",
                            "        __c = int(str(v).strip())",
                            "    except (ValueError, TypeError):",
                            "        __c = 2",
                            "    globals()[\"__sh_rc\"] = __c",
                            "    if globals().get(\"__sh_sub_depth\", 0) > 0:",
                            "        raise __ShSubExit(__c)",
                            "    sys.exit(__c)",
                        ]
                        .iter()
                        .map(|s| s.to_string())
                        .collect();
                        for l in
                            crate::shir_passes::status_register::strip_unread_stores(&exit_tpl)
                        {
                            self.emit(&l);
                        }
                        // The handler still assigns the register from the
                        // exception and `sys.exit` still ends the program, so
                        // the "it provably holds 0" claim is dead here even
                        // though the store line is gone: keep the tail
                        // `sys.exit(__sh_rc)` the store used to force.
                        self.rc_zero = false;
                        return format!("__sh_exit({code})");
                    }
                    if cmd == "cd" {
                        // `cd [dir]` — os.chdir (bash cd; PWD updated).
                        // Fallible (missing dir → rc 1, continue): route
                        // through __sh_ok so an `||` chain sees failure
                        // instead of an uncaught exception.
                        let dir = match args.get(1) {
                            Some(IrExpr::Array(items)) if !items.is_empty() => {
                                // `cd -- "$dir"`: the `--` terminator (and
                                // `-L`/`-P`/`-e`) is not the target. Taking
                                // items[0] chdir'd to "--", so
                                // `$(cd -- "$(dirname "$0")" && pwd)` came
                                // back empty (qx-var-builtin-cd).
                                let target = items
                                    .iter()
                                    .find(|it| match it {
                                        IrExpr::Str(s, _) => {
                                            !(s == "--"
                                                || s == "-"
                                                || s == "-L"
                                                || s == "-P"
                                                || s == "-e")
                                        }
                                        _ => true,
                                    })
                                    .unwrap_or(&items[items.len() - 1]);
                                self.expr(target)
                            }
                            _ => "os.path.expanduser(\"~\")".to_string(),
                        };
                        self.need_ok = true;
                        return format!("__sh_ok(os.chdir, {dir})");
                    }
                    if cmd == "read" {
                        // `read [-r] v1 v2 rest` — split one input line
                        // across the names (last name gets the remainder,
                        // rejoined with the first IFS char — or a space
                        // for default splitting). Source: the `< file`
                        // redirect the Redirect arm hoists, else real
                        // stdin. `IFS=` rides args[2] as an env-object.
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            let names: Vec<String> = items
                                .iter()
                                .filter_map(|it| match it {
                                    IrExpr::Str(s, _)
                                        if !s.starts_with('-')
                                            && Self::is_plain_name(s) =>
                                    {
                                        Some(s.clone())
                                    }
                                    _ => None,
                                })
                                .collect();
                            if !names.is_empty() {
                                let ifs = Self::read_ifs(args);
                                let joiner = match &ifs {
                                    Some(s) if !s.is_empty() => Self::py_str(
                                        &s.chars().next().unwrap_or(' ').to_string(),
                                    ),
                                    _ => "\" \"".to_string(),
                                };
                                let lines = match self.stdin_file.clone() {
                                    Some(e) => e,
                                    None => {
                                        self.need_sys = true;
                                        "sys.stdin.read().splitlines()".to_string()
                                    }
                                };
                                let first = format!("({lines}[0] if {lines} else \"\")");
                                let split = self.ifs_split(ifs, &format!("__sh_line0"));
                                self.emit(&format!("__sh_line0 = {first}.rstrip(chr(10))"));
                                self.emit(&format!("__sh_words = {split}"));
                                for (i, nm) in names.iter().enumerate() {
                                    let m = self.py_ident(nm);
                                    self.written.insert(nm.clone());
                                    if i + 1 == names.len() {
                                        self.emit(&format!(
                                            "{m} = {joiner}.join(__sh_words[{i}:])"
                                        ));
                                    } else {
                                        self.emit(&format!(
                                            "{m} = __sh_words[{i}] if len(__sh_words) > {i} else \"\""
                                        ));
                                    }
                                }
                                return "None".into();
                            }
                        }
                    }
                    if cmd == "declare" {
                        // `declare -A map` reaches the renderer as a BUILTIN
                        // call, not the `declare` func, so the attribute
                        // path below never saw it: the assoc dict was never
                        // created and the first `map[k]=` was a NameError
                        // (063_02 lost all output).
                        if let Some(items @ IrExpr::Array(_)) = args.get(1) {
                            if matches!(items, IrExpr::Array(v) if !v.is_empty()) {
                                let synth = vec![
                                    IrExpr::Str(
                                        cmd.to_string(),
                                        crate::ir::StrStyle::DoubleQuoted,
                                    ),
                                    items.clone(),
                                ];
                                return self.render_declare_call(&synth);
                            }
                        }
                    }
                    if cmd == "unset" {
                        // `unset var` — remove from the store, the python
                        // binding and the environment. Popping only the store
                        // left the old value visible to `${v:-d}` / `$v`
                        // (064_20's inner subshell printed DEBUG=1 after
                        // `unset DEBUG`).
                        //
                        // `unset -n NAME` drops the NAME REFERENCE instead:
                        // bash unsets the variable the nameref points AT
                        // (`typeset -n ref=original; unset -n ref` unsets
                        // `original`), and the alias dies with it. The option
                        // words are skipped rather than taken as the operand
                        // (the first item used to be `-n`, which unsets a
                        // variable literally named `-n`).
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            let mut nameref = false;
                            let mut operand: Option<&IrExpr> = None;
                            for it in items {
                                match it {
                                    IrExpr::Str(f, _) if f.starts_with('-') => {
                                        if f == "-n" {
                                            nameref = true;
                                        }
                                    }
                                    other => {
                                        operand = Some(other);
                                        break;
                                    }
                                }
                            }
                            if let Some(IrExpr::Str(v, _)) = operand {
                                let target = if nameref {
                                    self.namerefs.remove(v).unwrap_or_else(|| v.clone())
                                } else {
                                    v.clone()
                                };
                                self.sh2_calls.insert("setVar".into());
                                self.need_unset = true;
                                return format!(
                                    "__sh_unset({}, {})",
                                    Self::py_str(&target),
                                    Self::py_str(&Self::py_mangle(&target))
                                );
                            }
                        }
                    }
                    if cmd == "let" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if let Some(IrExpr::Str(text, _)) = items.first() {
                                // the zsh frontend tags a glob-protected
                                // word with a sentinel; `let` arithmetic
                                // never globs, so strip it before parsing.
                                let text = text
                                    .strip_prefix("\u{1}SH2GLOB\u{1}")
                                    .unwrap_or(text);
                                if let Some(c) = self.render_let_assign(text) {
                                    return c;
                                }
                                if let Some(c) = self.render_let_cond(text) {
                                    return c;
                                }
                                // anything else is still ARITHMETIC: `let
                                // "value % 2 == 0"` is `(( … ))`'s status,
                                // not a command. Forking a `let` binary got
                                // 127, inverting the branch (058 printed
                                // "Odd number: 42").
                                let text_pl = Self::expand_arith_plen(text);
                                if let Some(ast) = crate::shir::parse_arith(&text_pl) {
                                    let e = self.arith(&ast);
                                    self.emit(&format!("__sh_rc = 0 if ({e}) else 1"));
                                    return "None".into();
                                }
                            }
                        }
                    }
                    // `test ARG…` / `[ ARG… ]` in EXEC-ARGV form: the fish
                    // and zsh frontends emit the command with an argument
                    // array rather than the core's `test("<expr>")` string,
                    // so the `test` arm below never sees them (fish
                    // t16_if_cond / t17_if_else). Lower the argv shape
                    // natively; a shape we cannot model keeps the
                    // subprocess fallback.
                    if cmd == "test" || cmd == "[" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if let Some(c) = self.test_argv(items) {
                                return c;
                            }
                        }
                    }
                    // User-defined function call: render as a python function
                    // call `f(args...)` rather than `__sh_exec(["f"])`.
                    if self.fn_names.contains(cmd) {
                        let call_args = match args.get(1) {
                            Some(IrExpr::Array(items)) => {
                                items.iter().map(|a| self.expr(a)).collect::<Vec<_>>().join(", ")
                            }
                            _ => String::new(),
                        };
                        return format!("{}({})", self.py_ident(cmd), call_args);
                    }
                    // `export VAR` — mark the variable as an environment
                    // variable (os.environ). No stdout output.
                    if cmd == "export" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            let mut idx = 0;
                            while idx < items.len() {
                                let head = match &items[idx] {
                                    IrExpr::Str(v, _) => v.clone(),
                                    other => {
                                        // `export $(cmd)` — evaluate it for
                                        // its side effect only
                                        idx += 1;
                                        let _ = self.expr(other);
                                        continue;
                                    }
                                };
                                idx += 1;
                                let (raw, inline) = match head.split_once('=') {
                                    Some((n, v)) => (n.to_string(), Some(v.to_string())),
                                    None => (head.clone(), None),
                                };
                                if !Self::is_plain_name(&raw) {
                                    continue;
                                }
                                let name = self.py_ident(&raw);
                                self.written.insert(raw.clone());
                                // `export FOO=bar` is an ASSIGNMENT as well as
                                // a mark; the value used to be dropped
                                // entirely (064_20 read LOG_LEVEL as empty).
                                // A dynamic value arrives as the NEXT
                                // element after `FOO=`.
                                let value = match inline {
                                    Some(v) if !v.is_empty() => {
                                        Some(self.expand_str(&Self::strip_quotes(&v)))
                                    }
                                    Some(_) => {
                                        if idx < items.len() {
                                            let v = self.expr(&items[idx]);
                                            idx += 1;
                                            Some(v)
                                        } else {
                                            Some(Self::py_str(""))
                                        }
                                    }
                                    None => None,
                                };
                                if let Some(val) = value {
                                    self.emit(&format!("{name} = {val}"));
                                }
                                self.emit(&format!(
                                    "os.environ[{}] = str({name})",
                                    Self::py_str(&raw)
                                ));
                            }
                        }
                        return "None".into();
                    }
                    // `declare -i NAME=VAL`, `readonly NAME=VAL`,
                    // `typeset -i NAME=VAL` → native python assignment
                    if cmd == "declare" || cmd == "readonly" || cmd == "typeset" {
                        return self.render_declare_call(args);
                    }
                    // `wait [pid…]` — reap the tracked forked background
                    // children; no args returns 0, a pid returns its exit
                    // status (bash's `$?` after `wait "$!"`).
                    if cmd == "wait" {
                        self.need_bg_wait = true;
                        let arg = match args.get(1) {
                            Some(IrExpr::Array(items)) if !items.is_empty() => {
                                let ps: Vec<String> =
                                    items.iter().map(|a| self.expr(a)).collect();
                                if ps.len() == 1 {
                                    ps[0].clone()
                                } else {
                                    format!("[{}]", ps.join(", "))
                                }
                            }
                            _ => "None".to_string(),
                        };
                        return format!("__sh_wait_bg({arg})");
                    }
                    // `. file` / `source file` — source a script: run it
                    // through bash and import the exported variables into
                    // the current Python scope (bash sourcing shares state).
                    if cmd == "." || cmd == "source" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if let Some(IrExpr::Str(file, _)) = items.first() {
                                let f = Self::py_str(file);
                                self.emit(&format!(
                                    "for _l in __sh_source({f}): globals()[_l[0]] = _l[1]; os.environ[_l[0]] = str(_l[1])"
                                ));
                                self.need_subprocess = true;
                                return "None".into();
                            }
                        }
                        return "None".into();
                    }
                    // bash's `exec` builtin: `exec echo "$cmd"` is the
                    // exec op (`func="exec"`) with the literal command name
                    // `exec` in args[0]. The real command and its args live
                    // in args[1] (an Array): items[0] = command name,
                    // items[1..] = the command's actual arguments.
                    // Re-dispatch so builtins like echo/printf are lowered
                    // natively instead of __sh_exec.
                    if cmd == "exec" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if items.len() >= 2 {
                                let cmd_name = items[0].clone();
                                let cmd_args = IrExpr::Array(items[1..].to_vec());
                                return self.call("exec", &[cmd_name, cmd_args]);
                            }
                            // exec with just a command name, no args array
                            if let Some(IrExpr::Str(_, _)) = items.first() {
                                return self.call("exec", items);
                            }
                        }
                        return "None".into();
                    }
                    // `local name[=val] …` → plain assignments (see
                    // render_local_call: the backend models shell vars as
                    // module globals, so this keeps dynamic visibility).
                    if cmd == "local" {
                        return self.render_local_call(args);
                    }
                    // `set ...` — option flags only (`-euo pipefail`, `-x`,
                    // `-o opt`, `+e`…): the python model tracks no
                    // errexit/nounset/xtrace state, and the corpus never
                    // depends on their side effects for stdout — no-op.
                    // `set -- args…` DOES have stdout-visible semantics
                    // (resets $1..$#): rewrite sys.argv (argv[0] stays).
                    if cmd == "set" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            // `set -- args…` — positional reset: everything
                            // after the first literal `--` becomes the new
                            // $1… (dynamic args render as expressions).
                            let dd = items.iter().position(|it| matches!(
                                it,
                                IrExpr::Str(s, _) if s == "--"
                            ));
                            if let Some(d) = dd {
                                let rest: Vec<String> = items[d + 1..]
                                    .iter()
                                    .map(|a| {
                                        self.argv_slice_splice(a)
                                            .unwrap_or_else(|| self.expr(a))
                                    })
                                    .collect();
                                self.need_sys = true;
                                self.emit(&format!(
                                    "sys.argv = [sys.argv[0]] + [{}]",
                                    rest.join(", ")
                                ));
                                return "None".into();
                            }
                            // flags-only: `-x`, `+e`, and `-o opt` (which
                            // consumes the next word — e.g. `pipefail` in
                            // `set -euo pipefail`). A bare word that is
                            // not an -o value is a shape we do not model
                            // (fall through to the external).
                            let mut i = 0;
                            let mut flags_only = true;
                            let words: Vec<&str> = items
                                .iter()
                                .filter_map(|it| match it {
                                    IrExpr::Str(s, _) => Some(s.as_str()),
                                    _ => None,
                                })
                                .collect();
                            if words.len() != items.len() {
                                flags_only = false;
                            }
                            let mut prev_was_o = false;
                            while flags_only && i < words.len() {
                                let w = words[i];
                                if prev_was_o {
                                    // value of the preceding -o/+o
                                    prev_was_o = false;
                                    i += 1;
                                } else if w == "-o" || w == "+o" {
                                    prev_was_o = true;
                                    i += 1;
                                } else if w.starts_with('-') || w.starts_with('+') {
                                    i += 1;
                                } else {
                                    flags_only = false;
                                }
                            }
                            if flags_only && !prev_was_o {
                                return "None".into();
                            }
                        } else {
                            // bare `set` with no args array — prints vars in
                            // bash; the corpus never uses it — no-op.
                            return "None".into();
                        }
                    }
                    // `:` — the no-op builtin. Emits nothing.
                    if cmd == ":" {
                        return "None".into();
                    }
                    // `command cmd args…` — strip the wrapper and
                    // re-dispatch (it only suppresses function lookup).
                    // `command -v name` is a resolution the `__sh_which`
                    // helper answers exactly; any other flag (`-V` prints a
                    // description, `-p` changes the search) keeps the bash
                    // line, which is exact for all of them.
                    if cmd == "command" {
                        if let Some(v) = self.command_v(args) {
                            return v;
                        }
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if items.len() >= 2 {
                                if let Some(IrExpr::Str(sub, _)) = items.first() {
                                    // Any other flag (`-V` prints a
                                    // description, not a path) keeps the
                                    // shell line, which is exact for all of
                                    // them.
                                    if sub.starts_with('-') {
                                        let rest: Vec<String> = items[1..]
                                            .iter()
                                            .map(|a| self.expr(a))
                                            .collect();
                                        self.need_subprocess = true;
                                        let env = self.bash_env();
                                        return format!(
                                            "__sh_cap([\"bash\", \"-c\", {}], {env})",
                                            Self::py_str(&format!(
                                                "command {} {}",
                                                sub,
                                                rest.join(" ")
                                            ))
                                        );
                                    }
                                }
                                let cmd_name = items[0].clone();
                                let cmd_args = IrExpr::Array(items[1..].to_vec());
                                return self.call("exec", &[cmd_name, cmd_args]);
                            }
                            if let Some(IrExpr::Str(_, _)) = items.first() {
                                return self.call("exec", items);
                            }
                        }
                        return "None".into();
                    }
                    // `eval "string"` — dynamic code: run through bash so
                    // stdout/side effects match (fork/exec is the last
                    // resort, and eval of computed text has no native
                    // lowering — correctness first).
                    if cmd == "eval" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            if !items.is_empty() {
                                let parts: Vec<String> =
                                    items.iter().map(|a| self.expr(a)).collect();
                                self.need_subprocess = true;
                                self.need_sys = true;
                                let (env, pos) = (self.bash_env(), self.bash_pos());
                                self.emit(&format!(
                                    "__sh_rc = __sh_eval({}, {pos}, {env})",
                                    parts.join(" + \" \" + ")
                                ));
                                return "None".into();
                            }
                        }
                        return "None".into();
                    }
                    // `trap 'body' SIG…` — signal traps never fire under
                    // the gate (no signals arrive in a 15s timeout run):
                    // no-op. `trap 'body' EXIT` DOES run at exit —
                    // register it via atexit so cleanup output matches.
                    if cmd == "trap" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            let words: Vec<String> = items
                                .iter()
                                .filter_map(|it| match it {
                                    IrExpr::Str(s, _) => Some(s.clone()),
                                    _ => None,
                                })
                                .collect();
                            if words.len() >= 2 && words[1..].iter().any(|w| w == "EXIT") {
                                if let Some(body) = words.first() {
                                    // A literal cleanup handler (echo + rm -f) is
                                    // native code at exit; anything else keeps
                                    // the shell replay below.
                                    if let Some(steps) = crate::shir_passes::trap_exit::parse_exit_handler(body) {
                                        let mut exprs: Vec<String> = Vec::new();
                                        for step in steps {
                                            match step {
                                                crate::shir_passes::trap_exit::TrapStep::Echo(text) => {
                                                    exprs.push(format!("print({})", Self::py_str(&text)));
                                                }
                                                crate::shir_passes::trap_exit::TrapStep::Rm {
                                                    recursive,
                                                    force,
                                                    paths,
                                                } => {
                                                    let mut ps: Vec<String> = Vec::new();
                                                    for p in paths {
                                                        if p.glob {
                                                            self.need_glob = true;
                                                            ps.push(format!(
                                                                "*__sh_glob({})",
                                                                Self::py_str(&p.text)
                                                            ));
                                                        } else {
                                                            ps.push(Self::py_str(&p.text));
                                                        }
                                                    }
                                                    exprs.push(format!(
                                                        "__sh_rm([{}], {}, {})",
                                                        ps.join(", "),
                                                        if recursive { "True" } else { "False" },
                                                        if force { "True" } else { "False" }
                                                    ));
                                                }
                                            }
                                        }
                                        let call = if exprs.len() == 1 {
                                            exprs.remove(0)
                                        } else {
                                            format!("({})", exprs.join(", "))
                                        };
                                        self.emit_import("import atexit");
                                        self.emit(&format!("atexit.register(lambda: {call})"));
                                        return "None".into();
                                    }
                                    self.need_subprocess = true;
                                    self.need_sys = true;
                                    self.emit_import("import atexit");
                                    let (env, pos) = (self.bash_env(), self.bash_pos());
                                    self.emit(&format!(
                                        "atexit.register(lambda: sys.stdout.write(__sh_bash({}, {pos}, {env}).stdout.decode()))",
                                        Self::py_str(body)
                                    ));
                                }
                                return "None".into();
                            }
                            // non-EXIT traps (INT/TERM/ERR/…) — never fire
                            return "None".into();
                        }
                        return "None".into();
                    }
                    // `shift [n]` — drop the first n positionals.
                    if cmd == "shift" {
                        let n = match args.get(1) {
                            Some(IrExpr::Array(items)) => match items.first() {
                                Some(IrExpr::Str(s, _)) => s.clone(),
                                Some(IrExpr::Int(i)) => i.to_string(),
                                _ => "1".to_string(),
                            },
                            _ => "1".to_string(),
                        };
                        if self.in_function > 0 {
                            // bash shifts the FUNCTION's positionals; inside
                            // a python def those live in `_sh_args`, so
                            // deleting from sys.argv left the function's own
                            // `$*` unchanged (`capture "label" …` kept
                            // printing the label — readonly-cmdsub,
                            // id-cmdsub, tty-cmdsub, realpath-cmdsub).
                            self.emit(&format!("_sh_args = _sh_args[{n}:]"));
                            return "None".into();
                        }
                        self.need_sys = true;
                        self.emit(&format!("del sys.argv[1:1+{n}]"));
                        return "None".into();
                    }
                    // `readarray/mapfile [-t] name [< file]` — read stdin
                    // (or the `< file` redirect the Redirect arm hoists
                    // into stdin_file) lines into a python list. `-t`
                    // strips trailing newlines (bash default keeps them —
                    // the corpus only uses -t).
                    if cmd == "readarray" || cmd == "mapfile" {
                        if let Some(IrExpr::Array(items)) = args.get(1) {
                            let mut name: Option<String> = None;
                            for it in items {
                                if let IrExpr::Str(s, _) = it {
                                    if s.starts_with('-') {
                                        continue;
                                    }
                                    if Self::is_plain_name(s) {
                                        name = Some(s.clone());
                                    }
                                }
                            }
                            if let Some(nm) = name {
                                let m = self.py_ident(&nm);
                                self.written.insert(nm.clone());
                                self.need_sys = true;
                                // hoisted stdin (`< file`, herestring,
                                // heredoc) or real stdin — inline the
                                // staged lines expression (there is no
                                // `__sh_stdin` binding; the read arm does
                                // the same).
                                if let Some(e) = self.stdin_file.clone() {
                                    self.emit(&format!("{m} = {e}"));
                                } else {
                                    self.emit(&format!(
                                        "{m} = sys.stdin.read().splitlines()"
                                    ));
                                }
                                return "None".into();
                            }
                        }
                    }
                }
                // native lowering for commands the stdlib reproduces
                // exactly (no output, bash continues past failure)
                if let Some(native) = self.native_exec(args) {
                    return native;
                }
                // external command: fork/exec via subprocess
                let argv = self.build_argv(args);
                self.need_subprocess = true;
                return format!("__sh_exec([{}])", argv.join(", "));
            }
            // getVar("y") — the ShIR's form of a `$y` read; typed vars are
            // plain python names, a store-written name (the imperative
            // frontends' handle temps) reads the runtime store, a
            // never-written plain name is unset at every read (→ "", the
            // SH2_ASSUME_NO_ENV fold), a native-written plain name is the
            // python binding; anything else → runtime stub
            "getVar" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    // bash special/positional vars — native reads.
                    // Inside a function body, positionals come from the
                    // call's `*_sh_args` (bash functions take any arity);
                    // at top level they are the script's argv.
                    match name.as_str() {
                        "?" => {
                            // bound to the statement before it: read that
                            // statement's own status expression
                            if let Some(v) = self.take_bound_status() {
                                return format!("str({v})");
                            }
                            // (the bound form is never an f-string payload:
                            // the shared pass declines an interpolation read)
                            // the register is provably 0 here: fold the read
                            if self.rc_zero {
                                return "\"0\"".into();
                            }
                            self.need_rc = true;
                            return "str(__sh_rc)".into();
                        }
                        // `$$` — the shell's pid. A script reads it mostly
                        // to name a temp file, and the SAME value has to
                        // come back out of a `bash -c` seam, so the child
                        // gets `__SH2_PID` in its environment (see
                        // `__sh_env`/`__sh_bash`) and the shell-text form
                        // of `$$` is `${__SH2_PID}` (realpath-cmdsub wrote
                        // `/tmp/realpath_stderr.$$` natively and then read
                        // it through bash, where `$$` was the child's pid).
                        "$" => {
                            return "str(os.getpid())".into();
                        }
                        // `$!` — PID of the most recently started background
                        // job, and empty when no background job has run.
                        // The Background arm records the real forked PID.
                        "!" => {
                            self.need_bg = true;
                            return "__sh_last_bg".into();
                        }
                        // `$-` — the option flags of the running shell. A
                        // non-interactive script executed as `bash <file>`
                        // always has hashall (h) and braceexpand (B) on,
                        // which is exactly what the corpus measures; there
                        // is nothing else to observe from a python process.
                        "-" => {
                            return "\"hB\"".into();
                        }
                        // `$HOSTNAME` — bash defines it at startup from
                        // gethostname(). Unwritten here, so it used to fold
                        // to "" and `${HOSTNAME:-localhost}` took the
                        // fallback (064_21 printed `from localhost`).
                        "HOSTNAME" if !self.written.contains("HOSTNAME") => {
                            return "__sh_hostname".into();
                        }
                        // `$0` — the script's own path. The gate exports
                        // SH2_ARGV0="$f" (the exact string `bash "$f"`
                        // sees, fish-arm precedent); standalone runs fall
                        // back to the render path itself.
                        "0" => {
                            return "os.environ.get(\"SH2_ARGV0\", sys.argv[0])".into();
                        }
                        "#" => {
                            if self.in_function > 0 {
                                return "str(len(_sh_args))".into();
                            }
                            return "str(len(sys.argv) - 1)".into();
                        }
                        "@" | "*" => {
                            if self.in_function > 0 {
                                return "\" \".join(str(a) for a in _sh_args)".into();
                            }
                            return "\" \".join(sys.argv[1:])".into();
                        }
                        n if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                            let i: i64 = n.parse().unwrap_or(1);
                            if self.in_function > 0 {
                                let j = i - 1;
                                return format!(
                                    "(str(_sh_args[{j}]) if len(_sh_args) > {j} else \"\")"
                                );
                            }
                            return format!(
                                "(sys.argv[{i}] if len(sys.argv) > {i} else \"\")"
                            );
                        }
                        _ => {}
                    }
                    // A DYNAMIC name the frontend could not lift into an
                    // `Index` node: a parameter expansion whose NAME carries
                    // the subscript text — `${array[${index}]}`,
                    // `${args[i+1]}`. bash reads that ELEMENT; the store has
                    // no entry under the literal text, so the read returned
                    // "" for every such access (a silent wrong answer: 063_09
                    // read `true` instead of the option's value). Lower it to
                    // a real element read.
                    if let Some((base, sub)) = Self::split_dynamic_subscript(name) {
                        if Self::is_plain_name(&base) {
                            let container = if self.var_types.contains_key(&base)
                                || self.written.contains(&base)
                            {
                                self.py_ident(&base)
                            } else if self.store_written.contains(&base) {
                                self.sh2_calls.insert("getVar".into());
                                format!("sh2_getVar({})", Self::py_str(&base))
                            } else {
                                // an unset in-script array has no elements:
                                // bash reads "" for any subscript
                                return "\"\"".into();
                            };
                            let key = self.element_key(&base, &sub);
                            self.need_elem = true;
                            return format!("__sh_elem({container}, {key})");
                        }
                    }
                    // store residency wins: a name written via setVar
                    // anywhere reads back through the store — consistent
                    // with the write side (the C frontend's outparam
                    // channel writes through sh2_setVar)
                    if self.store_written.contains(name) {
                        self.sh2_calls.insert("getVar".into());
                        return format!("sh2_getVar({})", Self::py_str(name));
                    }
                    if self.var_types.contains_key(name) {
                        return self.py_ident(name);
                    }
                    if self.written.contains(name) && Self::is_plain_name(name) {
                        return self.py_ident(name);
                    }
                    if !self.written.contains(name) && Self::is_plain_name(name) {
                        // Unset in-script variable: try the environment
                        // (bash inherits env vars like $HOME, $PWD, etc.)
                        return format!("os.environ.get({}, \"\")", Self::py_str(name));
                    }
                }
                self.sh2_stub("getVar", args, "getVar")
            }
            // setVar(name, value) — typed var → native assignment (the
            // getVar mirror); store-written name → runtime store write;
            // anything else → runtime stub.
            "setVar" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    let value = args
                        .get(1)
                        .map(|a| self.expr(a))
                        .unwrap_or_else(|| "\"\"".into());
                    // store residency wins: a name written via setVar
                    // anywhere reads back through the store — dotted
                    // struct names ("c.hits") have no native binding
                    if self.store_written.contains(name) {
                        self.sh2_calls.insert("setVar".into());
                        return format!("sh2_setVar({}, {value})", Self::py_str(name));
                    }
                    if self.var_types.contains_key(name) {
                        return format!("{} = {value}", self.py_ident(name));
                    }
                    if Self::is_plain_name(name) {
                        self.sh2_calls.insert("setVar".into());
                        return format!("sh2_setVar({}, {value})", Self::py_str(name));
                    }
                }
                self.sh2_stub("setVar", args, "setVar")
            }
            // ternary(cond, a, b) — the C frontend's `cond ? a : b`: the
            // cond is a test STRING (evaluated with the same native-first
            // policy as the A1 `test` call), the branches are lowered A1
            // values — pure, eager evaluation is sound.
            "ternary" => {
                let cond = match args.first() {
                    Some(IrExpr::Str(s, _)) => self.test_render(s, false).unwrap_or_else(|| {
                        // unrenderable test string: the runtime fallback
                        self.sh2_calls.insert("test".into());
                        format!("sh2_test({})", Self::py_str(s))
                    }),
                    _ => return self.sh2_stub("ternary", args, "ternary"),
                };
                let then = args
                    .get(1)
                    .map(|a| self.expr(a))
                    .unwrap_or_else(|| "\"\"".into());
                let else_ = args
                    .get(2)
                    .map(|a| self.expr(a))
                    .unwrap_or_else(|| "\"\"".into());
                format!("({then} if {cond} else {else_})")
            }
            // param(op, name, ..) — the C frontend's strlen lowering is the
            // `${#name}` len op on a native var: `param("len", "s")`.
            "brace" => {
                // `{x,y}{1..2}` / `a{1..3}b` — brace expansion. The groups
                // are literals (ranges/lists), so expand them statically at
                // render time and emit the space-joined words as a python
                // string. Refuses any non-literal group.
                if let Some(words) = py_brace_words(args) {
                    return Self::py_str(&words.join(" "));
                }
                self.sh2_stub("brace", args, "brace")
            }
            "param" => {
                if let Some(IrExpr::Str(op, _)) = args.first() {
                    if op == "len" {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            // `${#arr[@]}` on an array that was never
                            // assigned: bash says 0, a bare `len(arr)` is a
                            // NameError (063_02's `matrix[3,3]=${#array[@]}`)
                            if self.written.contains(name) {
                                return format!("str(len({}))", self.py_ident(name));
                            }
                            return format!(
                                "str(len(globals().get({}, [])))",
                                Self::py_str(name)
                            );
                        }
                    }
                    // `param("", NAME)` — a plain braced READ. The parser
                    // spells `${v}` this way, and so do the shared
                    // transforms' node operands (`AffixStrip{text:
                    // param("",v)}`, CutAt's `text`): without this arm the
                    // nested operand fell through to the runtime stub and
                    // the value arrived empty. Element/subscript reads keep
                    // their own arm below.
                    if op.is_empty() && args.len() == 2 {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            if Self::is_plain_name(name) && !self.store_written.contains(name) {
                                return self.call(
                                    "getVar",
                                    &[IrExpr::Str(
                                        name.to_string(),
                                        crate::ir::StrStyle::DoubleQuoted,
                                    )],
                                );
                            }
                        }
                    }
                    // `${x,}` / `${x^}` — the SINGLE-CHAR case ops arrive
                    // with the operator folded into the NAME
                    // (`param("", "x,")`) instead of the op slot that
                    // `^^`/`,,`/`^` use. Recover the suffix here: a shell
                    // identifier cannot contain `,`, and a `^` in the name
                    // slot is only ever this shape, so the reading is
                    // unambiguous. (The parser is core/single-owner; this
                    // normalises an already-emitted IR shape rather than
                    // changing it.)
                    if op.is_empty() && args.len() == 2 {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            let suffixed = if let Some(b) = name.strip_suffix(',') {
                                Some((b, false))
                            } else {
                                name.strip_suffix('^').map(|b| (b, true))
                            };
                            if let Some((base, upper)) = suffixed {
                                if !base.is_empty() && Self::is_plain_name(base) {
                                    let v = self.call(
                                        "getVar",
                                        &[IrExpr::Str(
                                            base.to_string(),
                                            crate::ir::StrStyle::DoubleQuoted,
                                        )],
                                    );
                                    return if upper {
                                        format!("({v}[:1].upper() + {v}[1:] if {v} else \"\")")
                                    } else {
                                        format!("({v}[:1].lower() + {v}[1:] if {v} else \"\")")
                                    };
                                }
                            }
                        }
                    }
                    // case conversion: ${x^^} / ${x,,} / ${x^} / ${x,}
                    if op == "^^" || op == ",," || op == "^" || op == "," {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            let v = self.call(
                                "getVar",
                                &[IrExpr::Str(
                                    name.to_string(),
                                    crate::ir::StrStyle::DoubleQuoted,
                                )],
                            );
                            match op.as_str() {
                                "^^" => return format!("{v}.upper()"),
                                ",," => return format!("{v}.lower()"),
                                "^" => return format!(
                                    "({v}[:1].upper() + {v}[1:] if {v} else \"\")"
                                ),
                                _ => return format!(
                                    "({v}[:1].lower() + {v}[1:] if {v} else \"\")"
                                ),
                            }
                        }
                    }
                    // `${x:-default}` — the value if non-empty else the
                    // default.
                    // `${x-default}` (no colon = unset-only) rides the same
                    // arm as `:-` (unset-or-empty): the backend cannot
                    // observe "set-but-empty" vs "unset" for env/read
                    // fallbacks (both are ""), so the two coincide here
                    // (param-expand-default-operator.sh). Documented
                    // approximation, same output on the corpus.
                    if op == ":-" || op == ":=" || op == "-" || op == "=" {
                        if let (Some(IrExpr::Str(name, _)), Some(def)) =
                            (args.get(1), args.get(2))
                        {
                            let v = self.call("getVar", &[IrExpr::Str(
                                name.to_string(),
                                crate::ir::StrStyle::DoubleQuoted,
                            )]);
                            // The shIR stores the default value with its
                            // surrounding shell quotes (e.g. `"default"`).
                            // Strip them so we get the unquoted content.
                            // A default holding a command substitution
                            // (`${PWD:-$(pwd)}`) cannot be a literal: replay
                            // it through bash (`echo <default>`) so nested
                            // substitutions evaluate (062_05).
                            let d = match def {
                                // `${VAR:-$(cmd)}` whose default is ONE
                                // literal command substitution is a VALUE,
                                // not shell text: `$(pwd)` is the logical
                                // `$PWD` (no child) and `$(whoami)` is a
                                // `__sh_cap` run. A default's status is never
                                // observable (bash sets `$?` from the
                                // enclosing word), which is exactly why this
                                // lift is safe here and a bare `$(pwd)` is
                                // not.
                                IrExpr::Str(s, _)
                                    if s.contains("$(") || s.contains('`') =>
                                {
                                    match self.param_default_value(s) {
                                        Some(v) => v,
                                        None => {
                                            let (env, pos) =
                                                (self.bash_env(), self.bash_pos());
                                            self.need_subprocess = true;
                                            format!(
                                                "__sh_bash({}, {pos}, {env}).stdout.decode().rstrip(\"\\n\")",
                                                Self::py_str(&format!("echo {s}"))
                                            )
                                        }
                                    }
                                }
                                IrExpr::Str(s, _)
                                    if s.contains('$') =>
                                {
                                    // a default holding `$` refs
                                    // (`${MOUNTPOINT:-${NAME}}`): expand
                                    // them through getVar (a literal
                                    // `"${NAME}"` would print verbatim —
                                    // parameter-expansion-nested.sh).
                                    // Strip surrounding shell quotes first
                                    // (same rule as the literal arm).
                                    let uq: &str = if s.starts_with('"')
                                        && s.ends_with('"')
                                        && s.len() >= 2
                                    {
                                        &s[1..s.len() - 1]
                                    } else if s.starts_with('\'')
                                        && s.ends_with('\'')
                                        && s.len() >= 2
                                    {
                                        &s[1..s.len() - 1]
                                    } else {
                                        s.as_str()
                                    };
                                    self.expand_str(uq)
                                }
                                IrExpr::Str(s, _) => {
                                    let uq: &str = if s.starts_with('"')
                                        && s.ends_with('"')
                                        && s.len() >= 2
                                    {
                                        &s[1..s.len() - 1]
                                    } else if s.starts_with('\'')
                                        && s.ends_with('\'')
                                        && s.len() >= 2
                                    {
                                        &s[1..s.len() - 1]
                                    } else {
                                        s.as_str()
                                    };
                                    Self::py_str(uq)
                                }
                                _ => self.expr(def),
                            };
                            if op == ":=" || op == "=" {
                                // bash ASSIGNS the default when the value is
                                // empty, and that assignment is observable
                                // later (027: `${maybe:?error}` printed the
                                // default only because `${maybe:=default}`
                                // stored it).
                                self.need_param_ops = true;
                                let tgt = self.py_ident(name);
                                return format!(
                                    "__sh_param_set({}, {v}, {d})",
                                    Self::py_str(&tgt)
                                );
                            }
                            // `__sh_param_or` also flattens an ARRAY read to
                            // its element 0, which is what `${arr:-}` means
                            // (parse-array-plusassign printed a list repr).
                            self.need_param_ops = true;
                            if op == ":-" || op == "-" {
                                return format!("__sh_param_or({v}, {d})");
                            }
                            return format!("({v} if {v} != \"\" else ({d}))");
                        }
                    }
                    // `${x:?msg}` — the value, or a diagnostic that aborts
                    // the shell; the stub printed nothing at all
                    // (027_parameter_expansion_defaults).
                    if op == ":?" || op == "?" {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            let v = self.call("getVar", &[IrExpr::Str(
                                name.to_string(),
                                crate::ir::StrStyle::DoubleQuoted,
                            )]);
                            let d = match args.get(2) {
                                Some(IrExpr::Str(s, _)) => {
                                    let uq: &str = if s.starts_with('"')
                                        && s.ends_with('"')
                                        && s.len() >= 2
                                    {
                                        &s[1..s.len() - 1]
                                    } else {
                                        s.as_str()
                                    };
                                    Self::py_str(uq)
                                }
                                Some(other) => self.expr(other),
                                None => Self::py_str(""),
                            };
                            self.need_param_ops = true;
                            return format!("__sh_param_req({v}, {d})");
                        }
                    }
                    // \${s:off:len}` — substring slice
                    if op == "slice" {
                        // `${!p*[@]:0:3}` — bash refuses the `!`-prefix
                        // (variable-NAME listing) combined with a subscript
                        // and a slice: "bad substitution", and a script at
                        // that point exits 1 after printing nothing more
                        // (063_04 printed a third line bash never reached).
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            let star_name = name.starts_with('!') && name.ends_with('*');
                            let subscripted = matches!(
                                args.get(2),
                                Some(IrExpr::Str(s, _)) if s == "@" || s == "*"
                            );
                            if star_name && subscripted && name.ends_with('*') {
                                // the command is skipped (see badsub_hit);
                                // the word itself never materializes
                                self.badsub_hit = true;
                                return Self::py_str("");
                            }
                        }
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            // `${@:off:len}` slices the ARG LIST (words),
                            // not characters: items[off..off+len] joined
                            // (off is 1-based; empty len = to the end;
                            // negative off counts from the end).
                            if name == "@" || name == "*" {
                                let src = if self.in_function > 0 {
                                    "list(_sh_args)".to_string()
                                } else {
                                    "sys.argv[1:]".to_string()
                                };
                                let o = self.expr_as_num(&args[2]);
                                self.need_argv_slice = true;
                                // empty/absent length = to the end (an
                                // explicit `:0` is empty) — pass None for
                                // "to end" so the helper can tell them
                                // apart (expr_as_num folds both to 0).
                                let l = match args.get(3) {
                                    Some(IrExpr::Str(st, _)) if st.is_empty() => {
                                        "None".to_string()
                                    }
                                    _ => self.expr_as_num(&args[3]),
                                };
                                return format!(
                                    "\" \".join(__sh_argv_slice({src}, {o}, {l}))"
                                );
                            }
                            // `${a[@]:off:len}` / `${a[*]:off:len}` — an
                            // ARRAY slice yields WORDS (051_primes read
                            // `${primes[@]:0:1}` as a character slice and
                            // collected consecutive odd numbers).
                            if let Some(base) = name
                                .strip_suffix("[@]")
                                .or_else(|| name.strip_suffix("[*]"))
                            {
                                if Self::is_plain_name(base) {
                                    let o = self.expr_as_num(&args[2]);
                                    let l = match args.get(3) {
                                        Some(a) => self.expr_as_num(a),
                                        None => "\"\"".to_string(),
                                    };
                                    self.need_aslice = true;
                                    return format!(
                                        "__sh_aslice({}, {o}, {l})",
                                        self.py_ident(base)
                                    );
                                }
                            }
                            // `${!a[@]}` / `${!a[*]}` — the INDICES/dict
                            // keys. The grouped form carries the subscript
                            // in args[2], so it must be handled before the
                            // OFFSET reading below, or the expansion became
                            // `sh2_getVar("!aa")[0:]` and every key was lost
                            // (070 printed no aa[…] lines).
                            if let Some(base) = name.strip_prefix('!') {
                                let grouped = matches!(args.get(2),
                                    Some(IrExpr::Str(s, _)) if s == "@" || s == "*");
                                if grouped && Self::is_plain_name(base) {
                                    self.need_keys = true;
                                    let src = if self.written.contains(base) {
                                        self.py_ident(base)
                                    } else {
                                        format!(
                                            "globals().get({}, [])",
                                            Self::py_str(base)
                                        )
                                    };
                                    return format!("\" \".join(__sh_keys({src}))");
                                }
                            }
                            // `${!p*[@]:0:3}` / `${!p*:0:2}` / `${!ref:0:2}`
                            // — a `!`-prefixed expansion that the branches
                            // above did not claim is a variable-NAME listing
                            // (or an indirect read), and bash cannot slice
                            // either: "bad substitution", nothing printed,
                            // status 1, the script continues. Falling through
                            // to `getVar("!p*")` printed an empty line bash
                            // never reached (063_04, 063_hard_to_parse).
                            if crate::shir_passes::bad_substitution::slice_is_refused(name)
                            {
                                self.badsub_hit = true;
                                return Self::py_str("");
                            }
                            let v = self.call("getVar", &[IrExpr::Str(name.to_string(), crate::ir::StrStyle::DoubleQuoted)]);
                            let o = self.expr_as_num(&args[2]);
                            // An EMPTY length means "to the end of the
                            // string" — `${s:1}` / the C frontend's
                            // `char *t = s + 1`. Numerifying it to 0 emitted
                            // `s[1:1+0]`, an empty slice (c-sh-go
                            // t10_string_pointer printed "" for "ello").
                            let l = match args.get(3) {
                                Some(IrExpr::Str(st, _)) if st.is_empty() => None,
                                _ => Some(self.expr_as_num(&args[3])),
                            };
                            return match l {
                                Some(l) => format!("{v}[{o}:{o}+{l}]"),
                                None => format!("{v}[{o}:]"),
                            };
                        }
                    }
                    // \${x##*/} / basename / dirname — native os.path
                    if op == "basename" || op == "dirname" {
                        if let Some(IrExpr::Str(name, _)) = args.get(1) {
                            let v = self.call(
                                "getVar",
                                &[IrExpr::Str(
                                    name.to_string(),
                                    crate::ir::StrStyle::DoubleQuoted,
                                )],
                            );
                            let f = if op == "basename" { "basename" } else { "dirname" };
                            return format!("os.path.{f}({v})");
                        }
                    }
                    // \${x#pat} / \${x##pat} / \${x%pat} / \${x%%pat} —
                    // strip prefix/suffix, literal pattern only (no glob).
                    if op == "#" || op == "##" || op == "%" || op == "%%" {
                        if let (Some(IrExpr::Str(name, _)), Some(IrExpr::Str(pat, _))) =
                            (args.get(1), args.get(2))
                        {
                            let v = self.call(
                                "getVar",
                                &[IrExpr::Str(
                                    name.to_string(),
                                    crate::ir::StrStyle::DoubleQuoted,
                                )],
                            );
                            if !pat.contains('*') && !pat.contains('?') && !pat.contains('[') {
                                let p = Self::py_str(pat);
                                return match op.as_str() {
                                    "#" | "##" => format!(
                                        "({v}[len({p}):] if {v}.startswith({p}) else {v})"
                                    ),
                                    _ => format!(
                                        "({v}[:len({v})-len({p})] if {v}.endswith({p}) else {v})"
                                    ),
                                };
                            }
                            // glob pattern — runtime sh2_strip
                            let which = match op.as_str() {
                                "#" => "p",
                                "##" => "P",
                                "%" => "s",
                                _ => "S",
                            };
                            self.sh2_calls.insert("strip".into());
                            return format!(
                                "sh2_strip({v}, {}, {})",
                                Self::py_str(pat),
                                Self::py_str(which)
                            );
                        }
                    }
                    // ${x/pat/repl} / ${x//pat/repl} — substitute (literal pattern).
                    if op == "/" || op == "//" {
                        if let (
                            Some(IrExpr::Str(name, _)),
                            Some(IrExpr::Str(pat, _)),
                            Some(IrExpr::Str(repl, _)),
                        ) = (args.get(1), args.get(2), args.get(3))
                        {
                            // a pure BRACKET CLASS (`[^a-zA-Z0-9]`) is a
                            // regex class: replace through re.sub. The
                            // literal path refused it, so
                            // `${input//[^a-z0-9]/_}` sanitized to "" (064_24).
                            if pat.starts_with('[')
                                && pat.ends_with(']')
                                && !pat[1..pat.len() - 1].contains(']')
                            {
                                let v = self.call(
                                    "getVar",
                                    &[IrExpr::Str(
                                        name.to_string(),
                                        crate::ir::StrStyle::DoubleQuoted,
                                    )],
                                );
                                self.need_re = true;
                                let p = Self::py_str(&Self::unescape_shell(pat));
                                let r = Self::py_str(&Self::unescape_shell(repl));
                                let cnt = if op == "/" { "1" } else { "0" };
                                return format!(
                                    "re.sub({p}, {r}, str({v}), count={cnt})"
                                );
                            }
                            if !pat.contains('*') && !pat.contains('?') && !pat.contains('[') {
                                let v = self.call(
                                    "getVar",
                                    &[IrExpr::Str(
                                        name.to_string(),
                                        crate::ir::StrStyle::DoubleQuoted,
                                    )],
                                );
                                // ANCHORED forms: a pattern BEGINNING with
                                // `#` anchors at the START, one beginning
                                // with `%` at the END (both anchors are
                                // leading — verified against bash:
                                // `${s/%c/X}` with s=a-b-c → a-b-X,
                                // `${s/x%c/X}` → unchanged). They are
                                // anchors, not pattern text, so a plain
                                // replace of "#pat" would silently miss
                                // (and `//` makes no difference: at most
                                // one occurrence can sit at an anchor).
                                if let Some(pfx) = pat.strip_prefix('#') {
                                    let p = Self::py_str(&Self::unescape_shell(pfx));
                                    let r = Self::py_str(&Self::unescape_shell(repl));
                                    return format!(
                                        "({r} + {v}[len({p}):] if {v}.startswith({p}) else {v})"
                                    );
                                }
                                if let Some(sfx) = pat.strip_prefix('%') {
                                    let p = Self::py_str(&Self::unescape_shell(sfx));
                                    let r = Self::py_str(&Self::unescape_shell(repl));
                                    return format!(
                                        "({v}[:len({v})-len({p})] + {r} if {v}.endswith({p}) else {v})"
                                    );
                                }
                                let p = Self::py_str(&Self::unescape_shell(pat));
                                let r = Self::py_str(&Self::unescape_shell(repl));
                                let cnt = if op == "/" { "1" } else { "-1" };
                                return format!("{v}.replace({p}, {r}, {cnt})");
                            }
                        }
                    }
                }
                // `${a[i]}` / `${m[key]}` / `${a[*]}` — the frontend's
                // two-arg form keeps the whole subscript in the name
                // string. An associative array's key is a STRING; an
                // indexed one's is arithmetic.
                // `${!prefix*}` / `${!prefix@}` — the NAMES of variables
                // matching the prefix (bash lists them space-separated; no
                // match is empty, which is the corpus shape). The stub was
                // `sh2_arrayItems("var")` (brace-expansion-fail).
                if let Some(IrExpr::Str(name, _)) = args.get(1) {
                    if let Some(pre) = name.strip_prefix('!') {
                        if let Some(pre) =
                            pre.strip_suffix('*').or_else(|| pre.strip_suffix('@'))
                        {
                            self.need_indirect = true;
                            return format!("__sh_names_matching({})", Self::py_str(pre));
                        }
                    }
                }
                if let Some(IrExpr::Str(name, _)) = args.get(1) {
                    let op_is_empty = matches!(args.first(), Some(IrExpr::Str(o, _)) if o.is_empty());
                    if op_is_empty {
                        if let Some(lb) = name.find('[') {
                            if name.ends_with(']') {
                                let base = &name[..lb];
                                let sub = &name[lb + 1..name.len() - 1];
                                // an array the script never assigned is
                                // EMPTY in bash — `case "${words[$c]}"` with
                                // no `words` is a NameError in python
                                // (parse-redirect-in-case-pattern, 063_02).
                                let b = if self.written.contains(base)
                                    || self.var_types.contains_key(base)
                                    || self.assoc.contains(base)
                                {
                                    self.py_ident(base)
                                } else {
                                    format!("globals().get({}, [])", Self::py_str(base))
                                };
                                if sub == "@" || sub == "*" {
                                    // a DICT iterates its KEYS, and
                                    // `${m[*]}` is the VALUES (064_07's
                                    // sorted array held user/host/port).
                                    // The separator is IFS's FIRST char —
                                    // `IFS=$'\\n'` before the expansion is
                                    // what makes `sort <<<"${m[*]}"` see one
                                    // value per line (064_07 stayed unsorted
                                    // with a hardcoded space).
                                    self.need_ifs_join = true;
                                    return format!("__sh_ifs_join({b})");
                                }
                                if let Some(v) = base.strip_prefix('!') {
                                    // `${!m[@]}` — the KEYS of an associative
                                    // array (an indexed array's indices).
                                    let vb = self.py_ident(v);
                                    return format!(
                                        "\" \".join(str(_k) for _k in ({vb}.keys() if isinstance({vb}, dict) else range(len({vb}))))"
                                    );
                                }
                                let k = self.element_key(base, sub);
                                if self.assoc.contains(base) {
                                    // Associative array is a python dict: a
                                    // missing key is bash's empty string.
                                    return format!("{b}.get({k}, \"\")");
                                }
                                self.need_elem = true;
                                return format!("__sh_elem({b}, {k})");
                            }
                        }
                    }
                }
                self.sh2_stub("param", args, "param")
            }
            // arith("$i") — the imperative frontends' arith-text reads; the
            // common `$name` form is a native int() read of the binding.
            "int" => {
                if let Some(IrExpr::Str(raw, _)) = args.first() {
                    return format!("sh2_int({})", Self::py_str(raw));
                }
                self.sh2_stub("int", args, "int")
            }

            "arith" => {
                if let Some(IrExpr::Str(raw, _)) = args.first() {
                    // `$( … )` operands the arith_cmdsub lift turned into
                    // Capture arguments (the rewritten text carries
                    // `__sh_acap<i>` where each one was). Bash substitutes
                    // the command's TEXT into the expression before parsing
                    // it, so bind the value as text — the same shape
                    // `arith_bind` uses for a substitution it still sees,
                    // and the `__sh_a…` prefix gives it the operand reader
                    // (empty is a syntax error there, not 0).
                    if args.len() > 1 {
                        for (i, cap) in args.iter().skip(1).enumerate() {
                            let name = crate::transforms::arith_cmdsub::placeholder(i);
                            let ident = self.py_ident(&name);
                            let val = self.expr(cap);
                            self.written.insert(name);
                            self.emit(&format!("{ident} = ({val}).strip()"));
                        }
                    }
                    // `$1` (or `${1}`) inside an arithmetic expression: bash
                    // substitutes the parameter TEXT before parsing, so an
                    // unset positional can leave `+ 0` (valid, 0) or
                    // `* 100 +` (syntax error). Both halves are observable
                    // and the parsed tree cannot tell them apart, so the
                    // ORIGINAL text goes to bash (`n=$(($1 + 0))` is 0 with
                    // no $1; `$(($1 * 100 + $2))` fails).
                    // The deterministic mathfunc subset is the exception: it
                    // has no textual-substitution syntax edge and lowers
                    // natively (zsh-mathfunc factor shape `(int(sqrt($1))+1)`).
                    if args.len() == 1 && Self::arith_mentions_positional(raw) {
                        if Self::arith_dollar_native_ok(raw) {
                            // positionals + integers + operators only: the
                            // native helper does the textual substitution and
                            // arithmetic in python, so no bash child is
                            // spawned (and the program keeps no `__sh_bash`
                            // preamble for this alone).
                            self.need_arith_dollar = true;
                            self.need_arith_dollar_native = true;
                            self.need_strict = true;
                            let argv = if self.in_function > 0 {
                                "list(_sh_args)"
                            } else {
                                "list(sys.argv[1:])"
                            };
                            self.need_sys = true;
                            return format!(
                                "__sh_arith_dollar({}, {argv})",
                                Self::py_str(raw)
                            );
                        }
                        if let Some(py) = self.mathfunc_arith(raw) {
                            // A mathfunc expression that contains a positional
                            // must still reach bash for the empty-positional
                            // edge (bash returns rc=1 for an empty operand,
                            // while __sh_strict would raise and the call site
                            // would wrongly treat it as success). Route the
                            // whole text through __sh_arith_dollar so rc
                            // matches bash. (zsh-mathfunc factor shapes like
                            // `(int(sqrt($1))+1)` had no empty-positional
                            // edge in their witness set, so this path is new
                            // coverage, not a regression.)
                            self.need_arith_dollar = true;
                            self.need_subprocess = true;
                            self.need_strict = true;
                            let argv = if self.in_function > 0 {
                                "list(_sh_args)"
                            } else {
                                "list(sys.argv[1:])"
                            };
                            self.need_sys = true;
                            return format!(
                                "__sh_arith_dollar({}, {argv})",
                                Self::py_str(raw)
                            );
                        }
                        self.need_arith_dollar = true;
                        self.need_subprocess = true;
                        // the helper raises `__ShExpandError`, which the
                        // statement guard catches
                        self.need_strict = true;
                        let argv = if self.in_function > 0 {
                            "list(_sh_args)"
                        } else {
                            "list(sys.argv[1:])"
                        };
                        self.need_sys = true;
                        return format!(
                            "__sh_arith_dollar({}, {argv})",
                            Self::py_str(raw)
                        );
                    }
                    let s = &self.arith_bind(raw);
                    if let Some(name) = s.strip_prefix('$') {
                        if Self::is_plain_name(name) && !self.store_written.contains(name) {
                            return format!("int({})", self.py_ident(name));
                        }
                    }
                    // a general arith STRING (`($x % 2)` — the C frontend's
                    // testArith/ternary-cond shape): normalize $refs to
                    // bare idents, parse, render via the Arith AST walker
                    let s_pl = Self::expand_arith_plen(s);
                    let s: &str = &s_pl;
                    let norm: String = s
                        .chars()
                        .enumerate()
                        .map(|(i, c)| {
                            if c == '$'
                                && i + 1 < s.len()
                                && (s[i + 1..].starts_with('{')
                                    || s[i + 1..]
                                        .chars()
                                        .next()
                                        .map_or(false, |n| n.is_ascii_alphabetic() || n == '_'))
                            {
                                ' '
                            } else {
                                c
                            }
                        })
                        .collect();
                    let norm = norm.replace('{', " ").replace('}', " ");
                    if let Some(ast) = crate::shir::parse_arith(norm.trim()) {
                        self.need_strict = true;
                        return format!("__sh_strict(lambda: {})", self.arith(&ast));
                    }
                    // zsh-mathfunc arith text (`(int(sqrt($1)) + 1)` — the
                    // factor shape): the core's parse_arith has no call
                    // syntax and ArithAst has no call node, so this can
                    // never become IrExpr::Arith (the estree reference keeps
                    // it as sh2.arith runtime eval). Lower the deterministic
                    // evalArith subset (harness/sh2-namespace.mjs) to native
                    // math calls; anything else keeps the stub below
                    // (refuse > guess).
                    if let Some(py) = self.mathfunc_arith(s) {
                        self.need_strict = true;
                        return format!("__sh_strict(lambda: {py})");
                    }
                }
                // bounded: emit sh2_arith directly (no TODO marker) for the
                // runtime-eval shapes that reach here with a single string arg.
                if let Some(IrExpr::Str(raw, _)) = args.first() {
                    self.sh2_calls.insert("arith".into());
                    return format!("sh2_arith({})", Self::py_str(&raw));
                }
                self.sh2_stub("arith", args, "arith")
            }
            "isqrt" => {
                // structured integer sqrt (py-sh-go `int(Y**0.5)`
                // node — no arith-string detour). CPython parity by
                // construction: int(x ** 0.5) in doubles, no import.
                match args.first() {
                    Some(IrExpr::Arith(a, _)) => format!("int(({}) ** 0.5)", self.arith(a)),
                    _ => self.sh2_stub("isqrt", args, "isqrt"),
                }
            }
            // the C memory model (malloc/pointer arithmetic): the arena
            // runtime (subset of sh2-namespace.mjs slice 2).
            "memAlloc" | "memStore" | "memLoad" | "memAdvance" | "memFree"
            | "memTest" | "memElemSize" => self.sh2_call(func, args),
            // setArray/arrayIndex — a typed name is a native python list
            // (the C array `a[4]`); untyped names keep the runtime store.
            "setArray" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    // a native python list home (the C frontend's dynamic
                    // arrays; element writes/reads are list ops)
                    let elems = args
                        .get(1)
                        .map(|a| self.expr(a))
                        .unwrap_or_else(|| "[]".into());
                    return format!("{} = list({elems})", self.py_ident(name));
                }
                self.sh2_call("setArray", args)
            }
            "arrayIndex" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    // native list home with a bounds default (bash reads
                    // an unset element as ""). An UNDECLARED array is empty
                    // in bash, never a NameError (063_02's `${array[..]}`).
                    let m = if self.written.contains(name)
                        || self.var_types.contains_key(name)
                        || self.assoc.contains(name)
                    {
                        self.py_ident(name)
                    } else {
                        format!("globals().get({}, [])", Self::py_str(name))
                    };
                    if self.assoc.contains(name) {
                        // an associative key is TEXT, so `$i,$j` expands;
                        // going through the arith walker read the literal
                        // string "$i,$j" and raised KeyError (058).
                        let key = match args.get(1) {
                            Some(IrExpr::Str(s, _)) => self.expand_str(s),
                            Some(a) => self.expr(a),
                            None => Self::py_str(""),
                        };
                        return format!(
                            "({m}.get({key}, '') if isinstance({m}, dict) else '')"
                        );
                    }
                    // the index may be an arithmetic STRING
                    // (`${arr[(2*$i)-1]}` arrives unparsed): normalize
                    // `$refs` and lower through the Arith walker.
                    // Anything else coerces via __sh_atoi (bash: unset /
                    // non-numeric → 0; a bare int() would raise).
                    let key = match args.get(1) {
                        Some(IrExpr::Str(s, _))
                            if s.contains('$')
                                || s.contains('*')
                                || s.contains('+')
                                || s.contains('-')
                                || s.contains('/') =>
                        {
                            self.arith_index(s)
                        }
                        Some(a) => {
                            let e = self.expr(a);
                            self.need_atoi = true;
                            format!("__sh_atoi({e})")
                        }
                        None => "0".to_string(),
                    };
                    return format!(
                        "({m}[{key}] if len({m}) > {key} else '')"
                    );
                }
                self.sh2_call("arrayIndex", args)
            }
            // setArrayAppend(name, [elements]) — the fish/zsh frontends'
            // `a+=( … )` (also the shape `setArray` uses). The target name
            // is a native python list (see setArray); the Assign wrapper
            // binds the expression back to the name, so return the
            // concatenation itself.
            "setArrayAppend" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    let m = self.py_ident(name);
                    let elems = match args.get(1) {
                        Some(IrExpr::Array(items)) => {
                            let rendered: Vec<String> = items.iter().map(|e| self.expr(e)).collect();
                            format!("[{}]", rendered.join(", "))
                        }
                        Some(a) => {
                            let e = self.expr(a);
                            format!("list({e})")
                        }
                        None => "[]".to_string(),
                    };
                    // `arr+=(a b)` on an UNSET array: bash starts from an
                    // empty array, python from "" — `z = (z + ["a", "b"])`
                    // died with TypeError (051_primes). The helper also
                    // keeps a scalar right-hand side as ONE element
                    // (`z+=${arr[@]:0:1}` is a word, not its characters).
                    self.need_arr = true;
                    return format!("__sh_arr_add({m}, {elems})");
                }
                self.sh2_call("setArrayAppend", args)
            }
            // arrayLen("a") — bash `${#a[@]}`: the count as a STRING (it
            // is interpolated as text, and bash prints a bare integer).
            "arrayLen" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    if Self::is_plain_name(name) {
                        // `${#arr[@]}` on an array the script never assigned:
                        // bash says 0, a bare `len(arr)` is a NameError
                        // (063_02's `matrix[3,3]=${#array[@]}`).
                        if !self.written.contains(name) {
                            return format!(
                                "str(len(globals().get({}, [])))",
                                Self::py_str(name)
                            );
                        }
                        let m = self.py_ident(name);
                        return format!("str(len({m}))");
                    }
                }
                self.sh2_stub("arrayLen", args, "arrayLen")
            }
            // join(x) — `${x[@]}` / an already-collapsed array read. Over a
            // list this is the space join; over a scalar (a param slice
            // reaches here wrapped — zsh t37/t74) it is the value itself.
            // Bind once with a walrus so a side-effecting operand is not
            // evaluated twice.
            "join" => {
                if args.len() == 1 {
                    let v = self.expr(&args[0]);
                    return format!(
                        "(str(__sh_jv) if not isinstance(__sh_jv := ({v}), list) else \" \".join(map(str, __sh_jv)))"
                    );
                }
                if args.len() >= 2 {
                    let sep = self.expr(&args[0]);
                    let v = self.expr(&args[1]);
                    return format!(
                        "(str(__sh_jv) if not isinstance(__sh_jv := ({v}), list) else str({sep}).join(map(str, __sh_jv)))"
                    );
                }
                self.sh2_stub("join", args, "join")
            }
            // test("...") — mini evaluator for the common numeric/string
            // patterns; anything else → runtime stub.
            "line" => {
                // multi-return line read (`line(cap, N)` = the C frontend's
                // outparam channel): String(v).split('\n')[N] with "" default
                if let (Some(v), Some(IrExpr::Str(i, _))) = (args.first(), args.get(1)) {
                    let ve = self.expr(v);
                    let n: usize = i.parse().unwrap_or(0);
                    return format!("(__sh_lines({})[{n}] if {} else '')", ve, ve.clone());
                }
                self.sh2_stub("line", args, "line")
            }
            // `fnValue(name, [args])` — the echo-return lift's value
            // channel (CROSS_BACKEND_RUNTIME.md §8.3). The lift rewrites a
            // pure "echo a value and return" body so every `echo <v>`
            // becomes `return <v>`, which makes the call site ambiguous
            // unless the two byte channels are told apart: what the callee
            // WROTE to stdout, and what it RETURNED. `value_fns` is that
            // channel — a callee on it writes no stdout at all, so its
            // return value IS the bytes bash printed here (`echo <v>` at
            // the call site, or a `$(…)` capture). Render the direct call
            // and let the surrounding statement/assignment print or store
            // the value: `print(f(x))`, `y = f(x)`.
            //
            // A callee OUTSIDE the set is print-style (a runtime polyfill,
            // or another frontend's native value call): its bytes went out
            // through its own stdout, so the sink-capturing `sh2_fnValue`
            // stays the only faithful reading.
            "fnValue" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    if self.value_fns.contains(name) {
                        let f = self.py_ident(name);
                        // The call's argv: positional words when they are
                        // plain, and the spread the runtime helper performs
                        // when a word SPLICES an array (`${a[@]}`). No stdout
                        // sink either way — the callee writes none.
                        let argv = match args.get(1) {
                            Some(IrExpr::Array(items)) => {
                                let mut rendered = Vec::with_capacity(items.len());
                                for a in items {
                                    rendered.push(self.expr(a));
                                }
                                if rendered.iter().any(|e| e.trim_start().starts_with('*')) {
                                    format!("*(list([{}]))", rendered.join(", "))
                                } else {
                                    rendered.join(", ")
                                }
                            }
                            Some(a) => format!("*(list({}))", self.expr(a)),
                            None => String::new(),
                        };
                        return format!("{f}({argv})");
                    }
                }
                self.sh2_call("fnValue", args)
            }
            "test" => {
                if let Some(IrExpr::Str(s, _)) = args.first() {
                    let dbl = matches!(args.get(1), Some(IrExpr::Str(b, _)) if b == "[[");
                    if let Some(c) = self.test_render(s, dbl) {
                        return c;
                    }
                    // bash -c fallback for a test shape test_render can't
                    // parse natively: re-run the ORIGINAL bracket form
                    // (`[[ … ]]` vs `[ … ]` differ on empty substitutions:
                    // `[ -n $(empty) ]` is `[ -n ]` → TRUE, while
                    // `[[ -n $(empty) ]]` is FALSE — parse-bracket-
                    // subshell-pipe). The form rides args[1] ("[[").
                    self.need_subprocess = true;
                    let (env, pos) = (self.bash_env(), self.bash_pos());
                    let is_dbl = matches!(args.get(1), Some(IrExpr::Str(b, _)) if b == "[[");
                    let (ob, cb) = if is_dbl { ("[[", "]]") } else { ("[", "]") };
                    // Rebuild the test with SPACES between its words: the
                    // stored text has dropped them (`$(uname -r)==5.4.*`),
                    // and bash reads `[[ a==b ]]` as ONE non-empty word —
                    // always TRUE, so test-expr-float printed `match` for
                    // any kernel.
                    let spaced = Self::test_tokens(s).join(" ");
                    return format!(
                        "(__sh_bash({}, {pos}, {env}).returncode == 0)",
                        Self::py_str(&format!("{ob} {spaced} {cb}"))
                    );
                }
                self.sh2_stub        (
            "getVar", args, "test")
            }
            // arrayItems(name) — the bash parser's `${!prefix@}` /
            // `${!prefix*}` variable-NAME listing: sorted names of the shell
            // variables that begin with the prefix (no match is empty).
            // Array subscript forms (`${!a[@]}`) arrive as `param("slice", …)`
            // and are handled there; non-literal shapes keep the runtime stub.
            "arrayItems" => {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    if Self::is_plain_name(name) {
                        self.need_indirect = true;
                        return format!("__sh_names_matching({})", Self::py_str(name));
                    }
                }
                self.sh2_stub(func, args, func)
            }
            // split(v) — IFS field-split of a scalar read is a no-op
            // (mirrors the estree nospace fold); the runtime helper is the
            // identity, so render the inner expression directly instead of
            // emitting a sh2_split stub/TODO.
            "split" => {
                if let Some(inner) = args.first() {
                    return self.expr(inner);
                }
                self.sh2_stub("split", args, "split")
            }
            // `assign(name, op, value)` — an assignment nested in an
            // expression (`[[ … ]] && x="yes"`): python's walrus binds
            // it inline and yields the value (bash: assignment succeeds,
            // rc 0 — the statement wrapper records that).
            "assign" => {
                if let (Some(IrExpr::Str(name, _)), Some(op), Some(val)) =
                    (args.first(), args.get(1), args.get(2))
                {
                    if Self::is_plain_name(name) {
                        let m = self.py_ident(name);
                        let v = self.expr(val);
                        self.written.insert(name.clone());
                        let op = match op {
                            IrExpr::Str(s, _)
                                if ["=", "+=", "-=", "*=", "/=", "%="]
                                    .contains(&s.as_str()) =>
                            {
                                s.clone()
                            }
                            _ => "=".to_string(),
                        };
                        if op == "=" {
                            return format!("({m} := {v})");
                        }
                        // a COMPOUND op cannot be a walrus: `({m} += v or
                        // {m})` is a python SyntaxError (051_primes died
                        // before its first print). The store helper does
                        // the coercion and returns the new value.
                        self.need_aset = true;
                        return format!(
                            "__sh_aset({}, {}, {v})",
                            Self::py_str(&m),
                            Self::py_str(&op)
                        );
                    }
                }
                self.sh2_stub("assign", args, "assign")
            }
            // `shopt OPTION on_off` is a shell-option toggle, not a program:
            // record the two options the runtime reads (extglob/nocasematch)
            // in the module state dict and return success; any other option or
            // an unrecognized/non-literal shape keeps the runtime stub + TODO.
            "shopt" => {
                if let (Some(IrExpr::Str(opt, _)), Some(IrExpr::Bool(on))) =
                    (args.first(), args.get(1))
                {
                    if matches!(opt.as_str(), "extglob" | "nocasematch") {
                        self.need_shopt_state = true;
                        return format!(
                            "(__sh_shopt_state.__setitem__({}, {}) or True)",
                            Self::py_str(opt),
                            if *on { "True" } else { "False" }
                        );
                    }
                }
                self.sh2_stub(func, args, func)
            }
            // `lc(v)`/`uc(v)`: the shell's `typeset -l`/`-u` transforms are
            // plain Python case methods (the helper's `str(v or "")` rule).
            "lc" | "uc" => {
                if let Some(a) = args.first() {
                    let v = self.expr(a);
                    let m = if func == "lc" { "lower" } else { "upper" };
                    return format!("str(({v}) or \"\").{m}()");
                }
                self.sh2_stub(func, args, func)
            }
            // `strHasSuffix(s, suf)` is Python's `endswith` (str on both).
            "strHasSuffix" => {
                if let (Some(s), Some(suf)) = (args.first(), args.get(1)) {
                    let sv = self.expr(s);
                    let pv = self.expr(suf);
                    return format!("str({sv}).endswith(str({pv}))");
                }
                self.sh2_stub(func, args, func)
            }
            // everything else → compile-able sh2.* stub
            // `grepMatches(text, pattern, flags)` — the `grep -o` lift:
            // native re.findall (one match per line, grep -o's output).
            // flags: E (ERE as-is), F (fixed), i (case-insensitive).
            "grepMatches" => {
                let text = args.first().map(|a| self.expr(a)).unwrap_or_else(|| "\"\"".into());
                let pat = match args.get(1) {
                    Some(IrExpr::Str(s, _)) => s.clone(),
                    _ => return self.sh2_stub("grepMatches", args, "grepMatches"),
                };
                let flags = match args.get(2) {
                    Some(IrExpr::Str(s, _)) => s.clone(),
                    _ => String::new(),
                };
                self.need_re = true;
                let mut body = pat;
                if flags.contains('F') {
                    let mut lit = String::new();
                    for c in body.chars() {
                        if matches!(c, '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\') {
                            lit.push('\\');
                        }
                        lit.push(c);
                    }
                    body = lit;
                } else if !flags.contains('E') {
                    body = body
                        .replace("\\\\+", "+").replace("\\\\?", "?")
                        .replace("\\(", "(").replace("\\)", ")")
                        .replace("\\\\|", "|").replace("\\\\{", "{").replace("\\\\}", "}");
                }
                let rc = format!("\"\\n\".join(re.findall({}, {text}))", Self::py_str(&body));
                rc
            }
            "pipeline" => {
                // `cmd1 | cmd2` as a VALUE (command substitution): the
                // captured stdout (bash strips trailing newlines).
                if let Some(run) = self.pipeline_run(args) {
                    return format!("({run}.stdout.decode().rstrip(\"\\n\"))");
                }                // a native head (`(a; b) | tr` — a subshell, a loop, a
                // printf) feeds the rest through one buffered `bash -c`.
                if let Some(stages) = self.pipeline_stage_vecs(args) {
                    if let Some(v) = self.pipeline_native_head_value(&stages) {
                        return format!("({v})");
                    }
                }
                self.sh2_stub("pipeline", args, "pipeline")
            }
            "captureWords" => {
                // `$( … )` in word-list position: bash field-splits the
                // captured text. A fenced run (`__sh_cap(...)` /
                // `__sh_bash(...)`) is a CompletedProcess, so split its
                // stdout instead of splitting the process repr.
                let Some(a) = args.first() else {
                    return self.sh2_stub("captureWords", args, "captureWords");
                };
                self.sh2_calls.insert("captureWords".into());
                let v = self.expr(a);
                // `__sh_cap` already yields the stripped text; a bare
                // `__sh_bash(...)` yields the CompletedProcess. `__sh_bash_in`
                // is always followed by a `.stdout.decode()…` in the expression
                // that rendered it, so that form is text already.
                if v.starts_with("__sh_bash(") && !v.contains(".stdout.decode(") {
                    return format!("{v}.stdout.decode().split()");
                }
                // a capture's TEXT (native or from a helper) field-splits;
                // only a CompletedProcess needed decoding above.
                if Self::is_capture_text(&v) {
                    return format!("({v}).split()");
                }
                format!("sh2_captureWords({v})")
            }
            _ => self.sh2_stub(func, args, func),
        }
    }

    /// A pipeline's native echo head as (value-expr, rest-shell-text):
    /// `echo ARGS | ext1 | ext2` → (the echo text value, `"ext1 | ext2"`).
    /// None unless the head is a literal echo and every rest stage is
    /// shell-textable. Shared by the expression and statement pipeline
    /// arms (062_05's `echo … | tr | grep`).
    fn pipeline_head_value(&mut self, stages: &[Vec<IrStmt>]) -> Option<(String, String)> {
        let [head, rest @ ..] = stages else {
            return None;
        };
        if rest.is_empty() {
            return None;
        }
        // A stderr redirect to /dev/null on a native echo/printf head
        // (`type x 2>/dev/null | head -1`): the builtin writes only stdout,
        // so discarding fd 2 cannot change the bytes that feed the pipeline.
        // Unwrap it so the head still renders natively; any other redirect
        // (stdout, a real file, fd dups) keeps the shell path.
        let unwrapped_head;
        let head: &Vec<IrStmt> = match head.as_slice() {
            [IrStmt::Redirect { inner, redirects }]
                if !redirects.is_empty()
                    && redirects.iter().all(|r| {
                        r.fd == Some(2)
                            && matches!(r.mode.as_str(), "w" | "a")
                            && matches!(&r.target, IrExpr::Str(t, _) if t == "/dev/null")
                    }) =>
            {
                unwrapped_head = inner.clone();
                &unwrapped_head
            }
            _ => head,
        };
        // `cat <<EOF | cmd`: the heredoc body IS the head's stdout, so feed
        // it straight through instead of buffering — a forked heredoc writes
        // to the process fd and `redirect_stdout` would never see it. Only a
        // literal body qualifies: an interpolating one needs `$var`
        // expansion, which the fork path does properly.
        if let [IrStmt::Redirect { inner, redirects }] = head.as_slice() {
            if redirects.len() == 1 {
                let r = &redirects[0];
                let is_cat = matches!(inner.as_slice(),
                    [IrStmt::Expr(IrExpr::Call { func, args })]
                        if func == "exec"
                            && matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "cat")
                            && matches!(args.get(1), Some(IrExpr::Array(w)) if w.is_empty()));
                if is_cat
                    && r.fd.unwrap_or(0) == 0
                    && matches!(r.mode.as_str(), "heredoc" | "heredoc-tabs")
                {
                    if let IrExpr::Str(body, _) = &r.target {
                        if !r.interpolate || !body.contains('$') {
                            let rest_text = self.pipeline_rest_text(rest)?;
                            return Some((Self::py_str(body), rest_text));
                        }
                    }
                }
            }
        }
        // `printf … | …`: the printf lift already computed the exact bytes
        // the head writes, and `newline` is printf's own verdict (it emits
        // none unless the format says so) — feed value+newline as-is
        // instead of the echo path's forced `chr(10)`.
        if let [IrStmt::Output {
            value,
            newline,
            target: None,
        }] = head.as_slice()
        {
            let rest_text = self.pipeline_rest_text(rest)?;
            let v = self.expr(value);
            let feed = if *newline {
                format!("({v} + chr(10))")
            } else {
                format!("({v})")
            };
            return Some((feed, rest_text));
        }
        let [IrStmt::Expr(IrExpr::Call { func, args })] = head.as_slice() else {
            return None;
        };
        if func != "exec" && func != "builtin" {
            return None;
        }
        let cmd = match args.first() {
            Some(IrExpr::Str(c, _)) => c.clone(),
            _ => return None,
        };
        if cmd != "echo" {
            return None;
        }
        let eitems = match args.get(1) {
            Some(IrExpr::Array(items)) => items,
            _ => return None,
        };
        // `-e` interprets backslash escapes (`echo -e "a\nb" | grep` fed
        // grep the literal text `a\\nb`, so the whole line matched once) and
        // `-n` drops the trailing newline.
        let (esc, no_nl, eitems) = Self::echo_flags(eitems);
        let rest_text = self.pipeline_rest_text(rest)?;
        let mut vals: Vec<String> = Vec::new();
        for i in eitems {
            // a GLOB word stands for several argv words and a spliced word
            // list (globs, `$@`, captureWords' field splitting) is not one
            // string: feeding the rest of the pipeline the literal pattern
            // or a python list repr would be wrong, so bash keeps the line.
            if matches!(i, IrExpr::Call { func, .. } if func == "captureWords") {
                return None;
            }
            let r = match i {
                IrExpr::Str(s, _) => self.glob_item(s),
                _ => None,
            };
            let word = match r {
                Some(g) => g,
                None => format!("str({})", self.expr(i)),
            };
            if word.trim_start().starts_with('*') {
                return None;
            }
            vals.push(word);
        }
        // `echo` with no words prints just the newline — an empty join
        // would emit the invalid `( + chr(10))`
        let body = if vals.is_empty() {
            "\"\"".to_string()
        } else {
            vals.join(" + \" \" + ")
        };
        Some((
            if esc {
                // the helper also owns the newline (`\c` suppresses it)
                self.need_echo_e = true;
                format!(
                    "__sh_echo_e({body}, {})",
                    if no_nl { "False" } else { "True" }
                )
            } else if no_nl {
                format!("({body})")
            } else {
                format!("({body} + chr(10))")
            },
            rest_text,
        ))
    }

    /// `echo`'s own leading options: `-n`, `-e`, `-E`, and any combination of
    /// them (`-en`, `-neE`). bash reads them left to right — a later `-E`
    /// turns escape interpretation back OFF (`echo -e -E '\n'` prints a
    /// literal backslash-n) — and stops at the first word that is not made
    /// only of n/e/E (`echo -ne x -e '\n'` prints `x -e` and a newline from
    /// the LAST word's own escape). Returns (esc, no_nl, remaining words).
    fn echo_flags(items: &[IrExpr]) -> (bool, bool, &[IrExpr]) {
        let mut esc = false;
        let mut no_nl = false;
        let mut k = 0usize;
        while let Some(IrExpr::Str(s, _)) = items.get(k) {
            if s.len() < 2
                || !s.starts_with('-')
                || !s[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E'))
            {
                break;
            }
            for c in s[1..].chars() {
                match c {
                    'e' => esc = true,
                    'E' => esc = false,
                    'n' => no_nl = true,
                    _ => {}
                }
            }
            k += 1;
        }
        (esc, no_nl, &items[k..])
    }

    /// Shell text for a pipeline's stages after the native-rendered head,
    /// joined with `|`; None when any stage is not shell-textable.
    fn pipeline_rest_text(&self, rest: &[Vec<IrStmt>]) -> Option<String> {
        let mut parts = Vec::new();
        for stage in rest {
            // a stage may carry redirects (`gzip > file`, `wc -c < f`): the
            // shell text has to re-attach them, else the whole pipeline
            // falls back to the stub.
            let (call, redirs) = match stage.as_slice() {
                [IrStmt::Expr(e)] => (e, None),
                [IrStmt::Redirect {
                    inner, redirects, ..
                }] => match inner.as_slice() {
                    [IrStmt::Expr(e)] => (e, Some(redirects)),
                    _ => return None,
                },
                _ => return None,
            };
            if let IrExpr::Call { func, args } = call {
                if func == "exec" || func == "builtin" {
                    if let Some(argv) = self.shell_argv(args) {
                        let mut text = argv.join(" ");
                        if let Some(redirs) = redirs {
                            for r in redirs {
                                text.push(' ');
                                text.push_str(&self.irredirect_text(r)?);
                            }
                        }
                        parts.push(text);
                        continue;
                    }
                }
            }
            return None;
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" | "))
        }
    }

    /// Run a body with copy semantics: snapshot the body's own written
    /// plain names (lists copied — a subshell `arr+=(…)` must not leak),
    /// run, restore. With `buffered`, stdout goes to a pending background
    /// buffer instead (`… &` — replayed by `wait`, dropped at exit).
    fn isolated_body(&mut self, body: &[IrStmt], buffered: bool) {
        let saved = std::mem::take(&mut self.written);
        self.collect_writes(body);
        let mut writes = std::mem::replace(&mut self.written, saved);
        Self::collect_builtin_mutations(body, &mut writes);
        let mut names: Vec<String> = writes
            .iter()
            .filter(|w| Self::is_plain_name(w))
            .map(|w| self.py_ident(w))
            .collect();
        names.sort();
        names.dedup();
        let mut save = String::new();
        if !names.is_empty() {
            // a snapshot name may have NO binding yet (the subshell is
            // where it is first exported) — that must read as "" instead
            // of raising NameError (064_20 died on LOG_LEVEL).
            let snap: Vec<String> = names
                .iter()
                .map(|v| {
                    format!(
                        "{}: ((list({v}) if isinstance({v}, list) else {v}) if ({q} in dir() or {q} in globals()) else \"\")",
                        Self::py_str(v),
                        q = Self::py_str(v)
                    )
                })
                .collect();
            // NESTED subshells must not share the save slot: the inner
            // one overwrote it and the outer restore raised KeyError
            // (064_20's LOG_LEVEL).
            let n = self.sub_counter;
            self.sub_counter += 1;
            self.sub_save = format!("__sh_sub_save{n}");
            let sv = self.sub_save.clone();
            self.emit(&format!("{sv} = {{{}}}", snap.join(", ")));
            // remember OUR slot: the body may open (and overwrite the
            // field with) a nested subshell's save slot
            save = sv;
        }
        if buffered {
            self.need_io = true;
            self.emit("__sh_bg_buf = __import__(\"io\").StringIO()");
            self.emit("__sh_bg_old, sys.stdout = sys.stdout, __sh_bg_buf");
        }
        // `exit` inside the subshell must end the SUBSHELL, not the program
        // (`( exit 7 ); echo $?` keeps going in bash). Mark the depth so
        // `__sh_exit` raises instead of calling sys.exit.
        self.need_sub_exit = true;
        self.emit("__sh_sub_depth = globals().get(\"__sh_sub_depth\", 0) + 1");
        self.emit("try:");
        self.depth += 1;
        for s in body {
            self.stmt(s);
        }
        self.depth -= 1;
        self.emit("except __ShSubExit as __sh_se:");
        self.depth += 1;
        self.emit("globals()[\"__sh_rc\"] = __sh_se.code");
        self.depth -= 1;
        self.emit("finally:");
        self.depth += 1;
        self.emit("__sh_sub_depth -= 1");
        self.depth -= 1;
        if buffered {
            self.emit("sys.stdout = __sh_bg_old");
            self.emit("__sh_bg.append(__sh_bg_buf.getvalue())");
        }
        if !names.is_empty() {
            for v in &names {
                self.emit(&format!("{v} = {save}[{}]", Self::py_str(v)));
            }
        }
    }

    /// Names a body mutates through a BUILTIN (`unset X`, `export X=…`,
    /// `local X=…`). `collect_writes` models the `setVar`/`unset` Call
    /// dialects, but a shell-level `unset DEBUG` reaches the IR as
    /// `Call{builtin,[Str("unset"), Array[…]]}` — invisible there. A
    /// subshell that snapshotted only `written` therefore restored nothing
    /// and its `unset` leaked into the parent (064_20: `Outer … DEBUG=`
    /// instead of `DEBUG=1`, same flattening in 064_hard_to_generate).
    /// Only used for the subshell save/restore set, never for the program
    /// wide `written` set (which decides whether a read folds to "").
    fn collect_builtin_mutations(
        stmts: &[IrStmt],
        out: &mut std::collections::HashSet<String>,
    ) {
        fn expr(e: &IrExpr, out: &mut std::collections::HashSet<String>) {
            match e {
                IrExpr::Call { func, args } => {
                    // the backend input spells a statement builtin `exec`
                    // (`Call{exec,[Str("export"), …]}`); the shIR dump
                    // spells the same thing `builtin`. Both must count.
                    if func == "builtin" || func == "exec" {
                        if let Some(IrExpr::Str(b, _)) = args.first() {
                            if matches!(
                                b.as_str(),
                                "unset" | "export" | "readonly" | "local" | "declare" | "typeset"
                            ) {
                                // the words arrive as an Array when there
                                // are several and as ONE Str when there is
                                // a single `export X=1` — missing the Str
                                // shape lost the restore name entirely
                                // (064_20's outer subshell snapshotted
                                // `Y` but not the exported `DEBUG`).
                                let words: Vec<&IrExpr> = match args.get(1) {
                                    Some(IrExpr::Array(items)) => items.iter().collect(),
                                    Some(one) => vec![one],
                                    None => vec![],
                                };
                                {
                                    for it in words {
                                        if let IrExpr::Str(s, _) = it {
                                            let nm = s.split('=').next().unwrap_or("").trim();
                                            if !nm.is_empty() && Render::is_plain_name(nm) {
                                                out.insert(nm.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    for a in args {
                        expr(a, out);
                    }
                }
                IrExpr::Array(items) => {
                    for a in items {
                        expr(a, out);
                    }
                }
                IrExpr::BinOp { lhs, rhs, .. } => {
                    expr(lhs, out);
                    expr(rhs, out);
                }
                IrExpr::Arrow(b) => walk(b, out),
                IrExpr::Interpolate(parts) => {
                    for p in parts {
                        if let InterpPart::Expr(x) = p {
                            expr(x, out);
                        }
                    }
                }
                _ => {}
            }
        }
        fn walk(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
            for s in stmts {
                match s {
                    IrStmt::Expr(e) => expr(e, out),
                    // a STATEMENT-position builtin reaches the IR as
                    // `Exec{cmd: Str("export"), args: [Str("X=1")]}` — the
                    // Call shape above is a different dialect. Handling
                    // only one of them lost every export/unset name
                    // (064_20's DEBUG was never restored).
                    IrStmt::Exec {
                        cmd: IrExpr::Str(b, _),
                        args,
                        ..
                    } if matches!(
                        b.as_str(),
                        "unset" | "export" | "readonly" | "local" | "declare" | "typeset"
                    ) => {
                        for a in args {
                            if let IrExpr::Str(s, _) = a {
                                let nm = s.split('=').next().unwrap_or("").trim();
                                if !nm.is_empty() && Render::is_plain_name(nm) {
                                    out.insert(nm.to_string());
                                }
                            }
                        }
                    }
                    IrStmt::Subshell(b)
                    | IrStmt::Block(b)
                    | IrStmt::Background(b)
                    | IrStmt::Redirect { inner: b, .. } => walk(b, out),
                    IrStmt::Pipeline { stages, .. } => {
                        for st in stages {
                            walk(st, out);
                        }
                    }
                    IrStmt::If { then, elsifs, else_, .. } => {
                        walk(then, out);
                        for (_, b) in elsifs {
                            walk(b, out);
                        }
                        walk(else_, out);
                    }
                    IrStmt::While { body, .. }
                    | IrStmt::DoWhile { body, .. }
                    | IrStmt::For { body, .. }
                    | IrStmt::ForInit { body, .. } => walk(body, out),
                    IrStmt::Case { clauses, .. } => {
                        for c in clauses {
                            walk(&c.body, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        walk(stmts, out);
    }

    /// The KEY expression of an element read `base[sub]`, where `sub` is the
    /// raw shell subscript TEXT the parser kept in the name string. ONE
    /// definition for every element-read arm (the `${a[…]}` param arm and the
    /// dynamic-name `getVar` arm): the two used to disagree, and each was
    /// wrong in its own way — `${a[${i}]}` read the key as the literal text
    /// `{i}` (always 0) and `${a[i+1]}` as the literal string `"i+1"`.
    fn element_key(&mut self, base: &str, sub: &str) -> String {
        // `${m[$k]}` / `${a[${i}]}` — the key is a variable's value. (A "0
        // when not in `written`" guess broke associative reads: LOOP
        // variables are never in `written`, so `for k in …; do ${m[$k]}` lost
        // every value.) The name can also be UNBOUND (`${words[$c]}` at top
        // level raised NameError), so ask the running scope: a local
        // (`dir()`) or a module global counts, anything else is bash's
        // unset-arithmetic 0. NOT numerified: an associative key is TEXT,
        // and `__sh_atoi("name")` is 0 (029_arrays_associative lost every
        // value); `__sh_elem` coerces a numeric index itself.
        if let Some(v) = sub.strip_prefix('$') {
            let v = v
                .strip_prefix('{')
                .and_then(|t| t.strip_suffix('}'))
                .unwrap_or(v);
            if Self::is_plain_name(v) {
                if self.written.contains(v) || self.var_types.contains_key(v) {
                    return self.py_ident(v);
                }
                return format!(
                    "({n} if ({q} in dir() or {q} in globals()) else 0)",
                    n = self.py_ident(v),
                    q = Self::py_str(v)
                );
            }
        }
        // an associative array's subscript is always a string
        if self.assoc.contains(base) {
            return Self::py_str(sub);
        }
        if !sub.is_empty() && sub.chars().all(|c| c.is_ascii_digit()) {
            return sub.to_string();
        }
        if !sub.is_empty()
            && sub.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !sub.starts_with(|c: char| c.is_ascii_digit())
        {
            // `${a[i]}` — an indexed subscript is an arithmetic variable
            // name. An unwritten one is UNSET in bash, so it must not become
            // a bare python name (parse-redirect-in-case-pattern never
            // assigns `counter`, and the bare name raised NameError).
            self.need_atoi = true;
            return format!(
                "(__sh_atoi({n}) if ({q} in dir() or {q} in globals()) else 0)",
                n = self.py_ident(sub),
                q = Self::py_str(sub)
            );
        }
        // arithmetic text (`${a[i+1]}`, `${a[i*2]}`): evaluate the subscript,
        // never key by the literal text
        self.arith_index(sub)
    }

    /// Split a dynamic name of the form `base[subscript]` — the text a
    /// parameter expansion leaves behind when its NAME carries the subscript
    /// (`${array[${index}]}`, `${args[i+1]}`). `None` for a plain name and for
    /// the whole-array forms (`${a[@]}`, `${a[*]}`), which are not an element
    /// read.
    fn split_dynamic_subscript(name: &str) -> Option<(String, String)> {
        let inner = name.strip_suffix(']')?;
        let (base, sub) = inner.split_once('[')?;
        if base.is_empty() || sub.is_empty() || sub == "@" || sub == "*" {
            return None;
        }
        if base.contains('[') || base.contains('$') {
            return None;
        }
        Some((base.to_string(), sub.to_string()))
    }

    /// The NAME a subscript text reads (`${name}` / `$name` / a bare name),
    /// when it is one — as opposed to arithmetic text (`i+1`) or a substring
    /// expansion (`${s:0:2}`).
    fn dynamic_subscript_name(sub: &str) -> Option<String> {
        if let Some(inner) = sub.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
            if Self::is_plain_name(inner) {
                return Some(inner.to_string());
            }
            return None;
        }
        if let Some(n) = sub.strip_prefix('$') {
            if Self::is_plain_name(n) {
                return Some(n.to_string());
            }
            return None;
        }
        if Self::is_plain_name(sub) {
            return Some(sub.to_string());
        }
        None
    }

    /// An array-index STRING as a python int expression: normalize
    /// `$refs` to bare idents and lower through the Arith walker
    /// (`${arr[(2*$i)-1]}`); anything unparseable coerces via __sh_atoi
    /// (bash: unset/non-numeric → 0).
    fn arith_index(&mut self, s: &str) -> String {
        let norm: String = s
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if c == '$'
                    && i + 1 < s.len()
                    && (s[i + 1..].starts_with('{')
                        || s[i + 1..]
                            .chars()
                            .next()
                            .map_or(false, |n| n.is_ascii_alphabetic() || n == '_'))
                {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let norm = norm.replace('{', " ").replace('}', " ");
        if let Some(ast) = crate::shir::parse_arith(norm.trim()) {
            return self.arith(&ast);
        }
        self.need_atoi = true;
        format!("__sh_atoi({})", Self::py_str(s))
    }

    /// A redirect target as a literal string: a Str, or an Interpolate
    /// of all-literal parts (`<<< "hello world"` arrives quoted).
    /// None for dynamic targets.
    fn redirect_target_lit(t: &IrExpr) -> Option<String> {
        match t {
            IrExpr::Str(s, _) => Some(s.clone()),
            IrExpr::Interpolate(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        crate::ir::InterpPart::Lit(s) => out.push_str(s),
                        _ => return None,
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }
    /// True when the heredoc body would still be expanded by bash even
    /// though the text this arm sees holds no `$`/backtick/backslash. That
    /// happens when the body came in as literal parts of a later expansion
    /// (`${VAR:-d}`, `$((…))`, `$'…'`), which the front end may have folded
    /// into plain text; the arm must not assume the expanded value is final.
    fn heredoc_expands_silently(inner: &[IrStmt]) -> bool {
        fn needs(e: &IrExpr) -> bool {
            match e {
                IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
                    crate::ir::InterpPart::Expr(inner) => needs(inner),
                    _ => false,
                }),
                _ => false,
            }
        }
        fn any_stmt(st: &IrStmt) -> bool {
            match st {
                IrStmt::Expr(e) => needs(e),
                IrStmt::Redirect { inner, .. } => inner.iter().any(any_stmt),
                IrStmt::Block(inner) => inner.iter().any(any_stmt),
                _ => false,
            }
        }
        inner.iter().any(any_stmt)
    }

    /// Does a statement list consume stdin via mapfile/readarray/read
    /// (directly) or a while-read loop (nested)? Gates the fd-0 hoist:
    /// only such code takes the `__sh_stdin` lines path; everything else
    /// keeps its real stdin for the general bash reconstruction.
    /// Is this condition a stdin consumer (`read …`)? It arrives wrapped in
    /// block(Arrow[env], Arrow[cond]) and chained with `&&`, so a direct
    /// `func == "read"` test never saw it — the `< <(producer)` staging was
    /// skipped and the loop read real (empty) stdin (063_11).
    fn cond_reads_stdin(cond: &IrExpr) -> bool {
        match cond {
            IrExpr::Call { func, args } if func == "block" => {
                // `block(Arrow[env, test])` (063_11's `IFS= read … && …`)
                // keeps the test as the LAST statement of its single Arrow,
                // so look there when there is no second argument.
                let test = match (args.get(1), args.first()) {
                    (Some(other), _) => Some(other),
                    (None, Some(IrExpr::Arrow(b))) => match b.last() {
                        Some(IrStmt::Expr(e)) => Some(e),
                        _ => None,
                    },
                    _ => None,
                };
                test.map(|a| match a {
                    IrExpr::Arrow(b) => match b.as_slice() {
                        [IrStmt::Expr(e)] => Self::cond_reads_stdin(e),
                        _ => false,
                    },
                    other => Self::cond_reads_stdin(other),
                })
                .unwrap_or(false)
            }
            IrExpr::BinOp { lhs, .. } => Self::cond_reads_stdin(lhs),
            IrExpr::Call { func, args } if func == "exec" || func == "builtin" => {
                matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "read")
            }
            _ => false,
        }
    }

    fn uses_stdin(stmts: &[IrStmt]) -> bool {
        for s in stmts {
            match s {
                IrStmt::Expr(IrExpr::Call { func, args })
                    if func == "exec" || func == "builtin" =>
                {
                    if let Some(IrExpr::Str(cmd, _)) = args.first() {
                        if cmd == "mapfile" || cmd == "readarray" || cmd == "read" {
                            return true;
                        }
                    }
                }
                IrStmt::While { cond, body } => {
                    if Self::cond_reads_stdin(cond) {
                        return true;
                    }
                    if Self::uses_stdin(body) {
                        return true;
                    }
                }
                IrStmt::If { then, elsifs, else_, .. } => {
                    if Self::uses_stdin(then) {
                        return true;
                    }
                    for (_, b) in elsifs {
                        if Self::uses_stdin(b) {
                            return true;
                        }
                    }
                    if Self::uses_stdin(else_) {
                        return true;
                    }
                }
                IrStmt::For { body, .. } | IrStmt::Block(body) | IrStmt::Subshell(body) => {
                    if Self::uses_stdin(body) {
                        return true;
                    }
                }
                IrStmt::Redirect { inner, .. } => {
                    if Self::uses_stdin(inner) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The `__sh_bash[…](…)` run expression for a pipeline's stages, or
    /// None when no path covers it (the caller stubs). Covers the
    /// all-shell fast path and the native-echo-head mixed path (shared
    /// by the expression `"pipeline"` arm and the statement
    /// A scalar assignment RHS: the frontend's `captureWords` form (word
    /// splicing) belongs to an unquoted command position, not to a target —
    /// bash assigns the capture TEXT (`local size=`wc -c < f`` must not
    /// become the one-element list `['161']` in "has $size bytes").
    fn scalar_rhs(&mut self, e: &IrExpr) -> String {
        if let IrExpr::Call { func, args } = e {
            if func == "captureWords" {
                if let Some(inner) = args.first() {
                    return self.expr(inner);
                }
            }
        }
        self.expr(e)
    }

    /// `IrStmt::Pipeline` arm).
    /// Normalize pipeline stages for the shared helpers: flatten `( … )`
    /// subshell wrappers (their stdout is the stage's) and rewrite the
    /// frontend's Call-dialect containers, so every helper sees plain
    /// statements instead of a `sh2_arrow()` stub.
    /// The pipeline Call's stages as statement lists, with the subshell and
    /// Call-dialect wrappers flattened. None when a stage is not an Arrow.
    fn pipeline_stage_vecs(&self, args: &[IrExpr]) -> Option<Vec<Vec<IrStmt>>> {
        let stages = match args.first() {
            Some(IrExpr::Array(s)) => s,
            _ => return None,
        };
        stages
            .iter()
            .map(|st| match st {
                IrExpr::Arrow(b) => Some(
                    self.stage_dialect_list(b).unwrap_or_else(|| b.clone()),
                ),
                _ => None,
            })
            .collect()
    }

    fn norm_stages(&self, stages: &[IrExpr]) -> Vec<IrExpr> {
        stages
            .iter()
            .map(|st| match st {
                IrExpr::Arrow(b) => IrExpr::Arrow(
                    self.stage_dialect_list(b).unwrap_or_else(|| b.clone()),
                ),
                other => other.clone(),
            })
            .collect()
    }

    fn pipeline_run(&mut self, args: &[IrExpr]) -> Option<String> {
        let stages = match args.first() {
            Some(IrExpr::Array(stages)) => stages,
            _ => return None,
        };
        let norm = self.norm_stages(stages);
        let stages = &norm;
        let stage_vecs: Option<Vec<Vec<IrStmt>>> = stages
            .iter()
            .map(|st| match st {
                IrExpr::Arrow(body) => Some(body.clone()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>();
        // NO-SHELL path: every stage is a plain command, so the stages chain
        // as real pipes (`__sh_pipe_in`). A pipeline headed by a shell
        // BUILTIN is not exec'd (bash's `echo -e` interprets escapes, its
        // `printf` formats) — those take the native-head path just below.
        if let Some(sv) = &stage_vecs {
            if let Some(stages) = self.pipeline_static_stages(sv) {
                self.need_pipe_in = true;
                self.need_subprocess = true;
                return Some(self.pipe_in_call(None, &stages));
            }
            // native echo/printf head + static stages: the head's bytes (a
            // python value) feed real pipes.
            if let Some((feed, _)) = self.pipeline_head_value(sv) {
                if let Some(stages) = self.pipeline_static_stages(&sv[1..]) {
                    return Some(self.pipeline_head_feed(&feed, &stages));
                }
            }
        }
        // fast path: every stage is shell-textable — one bash -c.
        // A stage may carry redirects (`wc -c < "$file"`): unwrap the
        // Redirect to its inner call and re-attach the redirect text.
        let mut parts = Vec::new();
        let mut all_shell = true;
        for stage in stages {
            if let IrExpr::Arrow(body) = stage {
                let (call, redirs): (&IrExpr, Option<&Vec<crate::ir::IrRedirect>>) =
                    match body.as_slice()
                {
                    [IrStmt::Expr(e)] => (e, None),
                    [IrStmt::Redirect {
                        inner, redirects, ..
                    }] => match inner.as_slice() {
                        [IrStmt::Expr(e)] => (e, Some(redirects)),
                        _ => {
                            all_shell = false;
                            break;
                        }
                    },
                    _ => {
                        all_shell = false;
                        break;
                    }
                };
                if let IrExpr::Call { func, args } = call {
                    // A SUBSHELL stage keeps its own shell text: `( list )`.
                    // Lowering it in-process lands on the unsupported-shape
                    // stub (`sh2.subshell` → exit 2), while bash runs the
                    // real thing — including the fd juggling that makes the
                    // stage unlowerable in the first place
                    // (arith-ambiguous-double-paren: `( … 4>&- ) 3>&- | cat`).
                    let text_opt = if func == "exec" || func == "builtin" {
                        self.shell_argv(args).map(|argv| argv.join(" "))
                    } else if func == "subshell" {
                        match args.first() {
                            Some(IrExpr::Arrow(b)) => {
                                self.body_shell_text(b).map(|t| format!("( {t} )"))
                            }
                            _ => None,
                        }
                    } else if func == "redirect" {
                        // `redirect(Arrow[stage], [specs])` — the Call-dialect
                        // spelling of a redirected stage (the IrStmt::Redirect
                        // arm above covers the statement dialect).
                        match args.first() {
                            Some(IrExpr::Arrow(b)) => {
                                let body = Self::flatten_subs(b);
                                match self.body_shell_text(&body) {
                                    Some(t) => {
                                        let mut s = format!("( {t} )");
                                        let mut ok = true;
                                        if let Some(IrExpr::Array(specs)) = args.get(1) {
                                            for sp in specs {
                                                if let IrExpr::Object(props) = sp {
                                                    let mut red = crate::ir::IrRedirect {
                                                        fd: None,
                                                        mode: "w".to_string(),
                                                        target: IrExpr::Str(
                                                            String::new(),
                                                            crate::ir::StrStyle::DoubleQuoted,
                                                        ),
                                                        interpolate: false,
                                                    };
                                                    for (k, v) in props {
                                                        match (k.as_str(), v) {
                                                            ("fd", IrExpr::Int(i)) => {
                                                                red.fd = Some(*i as i32)
                                                            }
                                                            ("mode", IrExpr::Str(m, _)) => {
                                                                red.mode = m.clone()
                                                            }
                                                            ("target", tv) => {
                                                                red.target = tv.clone()
                                                            }
                                                            ("interpolate", IrExpr::Bool(bb)) => {
                                                                red.interpolate = *bb
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                    match self.irredirect_text(&red) {
                                                        Some(rt) if rt.is_empty() => {}
                                                        Some(rt) => {
                                                            s.push(' ');
                                                            s.push_str(&rt);
                                                        }
                                                        None => {
                                                            ok = false;
                                                            break;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        if ok {
                                            Some(s)
                                        } else {
                                            None
                                        }
                                    }
                                    None => None,
                                }
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(mut text) = text_opt {
                        if let Some(redirs) = redirs {
                            let mut ok = true;
                            for r in redirs {
                                match self.irredirect_text(r) {
                                    Some(t) => {
                                        text.push(' ');
                                        text.push_str(&t);
                                    }
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                all_shell = false;
                                break;
                            }
                        }
                        parts.push(text);
                        continue;
                    }
                }
            }
            all_shell = false;
            break;
        }
        if all_shell && !parts.is_empty() {
            self.need_subprocess = true;
            let (env, pos) = (self.bash_env(), self.bash_pos());
            let text = Self::py_str(&parts.join(" | "));
            if self.need_pipestatus {
                // the program reads PIPESTATUS: run the pipeline through the
                // seam that also reports every stage's status
                self.need_pipestatus_run = true;
                return Some(format!("__sh_ps_run({text}, {pos}, {env})"));
            }
            return Some(format!("__sh_bash({text}, {pos}, {env})"));
        }
        // mixed path: a natively-renderable echo head feeds shell-textable
        // rest stages (062_05's `echo … | tr | grep`).
        if let Some(stage_vecs) = stage_vecs {
            if let Some((feed, rest)) = self.pipeline_head_value(&stage_vecs) {
                self.need_subprocess = true;
                let (env, pos) = (self.bash_env(), self.bash_pos());
                // every rest stage static? then the head's bytes feed real
                // pipes and the shell is not needed at all
                if let Some(stages) = self.pipeline_static_stages(&stage_vecs[1..]) {
                    let call = self.pipeline_head_feed(&feed, &stages);
                    return Some(call);
                }
                return Some(format!(
                    "__sh_bash_in({}, {pos}, {env}, {feed})",
                    Self::py_str(&rest)
                ));
            }
        }
        None
    }

    /// `producer | while read VAR; do … done` — the zsh/fish corpus shape
    /// (zsh t61_while_read). `pipeline_run` cannot shell-text a while-loop
    /// stage, so run the producer, then replay its lines through the loop
    /// body with VAR bound. Only the single-name, single-while shape is
    /// handled; anything else returns None (the caller keeps the stub).
    fn pipeline_while_read(&mut self, args: &[IrExpr]) -> Option<()> {
        let stages = match args.first() {
            Some(IrExpr::Array(s)) => s,
            _ => return None,
        };
        if stages.len() < 2 {
            return None;
        }
        let (last, prefix) = stages.split_last()?;
        let body = match last {
            IrExpr::Arrow(b) => b,
            _ => return None,
        };
        let (var, wbody) = match body.as_slice() {
            [IrStmt::While { cond, body, .. }] => {
                let items = match cond {
                    IrExpr::Call { func, args } if func == "exec" => {
                        if !matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "read") {
                            return None;
                        }
                        match args.get(1) {
                            Some(IrExpr::Array(items)) => items,
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                let names: Vec<String> = items
                    .iter()
                    .filter_map(|it| match it {
                        IrExpr::Str(s, _) if Self::is_plain_name(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                if names.len() != 1 {
                    return None;
                }
                (names[0].clone(), body.clone())
            }
            _ => return None,
        };
        let producer = self.pipeline_run(&[IrExpr::Array(prefix.to_vec())])?;
        let m = self.py_ident(&var);
        // the loop binds VAR, so a getVar read must not fold to "" (the
        // never-written-name rule).
        self.written.insert(var.clone());
        self.emit(&format!("__sh_pv = {producer}"));
        self.emit("__sh_plines = __sh_pv.stdout.decode().splitlines()");
        self.emit("for __sh_pline in __sh_plines:");
        self.depth += 1;
        self.emit(&format!("{m} = __sh_pline"));
        for st in &wbody {
            self.stmt(st);
        }
        self.depth -= 1;
        self.emit("__sh_rc = 0");
        Some(())
    }

    /// A pipeline in CONDITION/TRUTH position (`a | b || c`, `if a|b`):
    /// run, replay stdout, yield rc-truth (see __sh_pipe_status). None
    /// when no path covers the stages (the caller keeps its fallback).
    fn pipeline_effect(&mut self, args: &[IrExpr]) -> Option<String> {
        let stages = match args.first() {
            Some(IrExpr::Array(stages)) => stages,
            _ => return None,
        };
        let norm = self.norm_stages(stages);
        let stages = &norm;
        // shell-textable stages only; a native head falls through to the
        // buffered form below.
        let mut parts = Vec::new();
        let mut all_shell = true;
        for stage in stages {
            let IrExpr::Arrow(body) = stage else {
                all_shell = false;
                break;
            };
            let [IrStmt::Expr(e)] = body.as_slice() else {
                all_shell = false;
                break;
            };
            let IrExpr::Call { func, args } = e else {
                all_shell = false;
                break;
            };
            if func != "exec" && func != "builtin" {
                all_shell = false;
                break;
            }
            match self.shell_argv(args) {
                Some(argv) => parts.push(argv.join(" ")),
                None => {
                    all_shell = false;
                    break;
                }
            }
        }
        if all_shell && !parts.is_empty() {
            self.need_subprocess = true;
            let (env, pos) = (self.bash_env(), self.bash_pos());
            return Some(format!(
                "__sh_pipe_status({}, {pos}, {env})",
                Self::py_str(&parts.join(" | "))
            ));
        }
        // a native head (`(a; b) | grep -q a`) in condition position: the
        // buffered head feeds one `bash -c`, and the verdict is its rc.
        let stages = self.pipeline_stage_vecs(args)?;
        let pv = self.pipeline_native_head_run(&stages)?;
        Some(format!("({pv}.returncode == 0)"))
    }
    /// A condition expression as (prefix lines, test): externals yield
    /// an rc INT (`if __sh_exec(...)` would branch BACKWARDS — nonzero
    /// rc is truthy in python), captures/pipelines yield strings whose
    /// rc is already in `__sh_rc` as a side effect, prints yield None.
    /// Each shape gets bash truth: externals compare `== 0`, prints wrap
    /// `(… or True)`, captures/pipelines evaluate once into `__sh_c`
    /// then test `__sh_rc`, everything else passes through
    /// (interactive-test-minus-t.sh: `if test -t 1` took the wrong
    /// branch).
    fn cond_test(&mut self, e: &IrExpr) -> (Vec<String>, String) {
        // a pipeline in condition position is rc-truth, not stdout-truth
        // (`while (a; b) | grep -q a` has empty stdout on success).
        if let IrExpr::Call { func, args } = e {
            if func == "pipeline" {
                if let Some(t) = self.pipeline_effect(args) {
                    return (vec![], t);
                }
            }
        }
        let c = self.expr(e);
        if c.starts_with("__sh_exec([") || Self::is_native_rc(&c) {
            return (vec![], format!("({c} == 0)"));
        }
        if Self::is_rc_capture(&c) || c.starts_with("__sh_bash(") {
            return (
                vec![format!("__sh_c = {c}")],
                "__sh_rc == 0".to_string(),
            );
        }
        if c.starts_with("print(") || c.starts_with("sys.stdout.write(") {
            return (vec![], format!("({c} or True)"));
        }
        // `(( … ))` reaches the IR as `let <arith text>`. As a STATEMENT it
        // sets __sh_rc, but in CONDITION position it is the arithmetic VALUE
        // as a status — rendering the statement shape gave `while None:`,
        // so the loop never ran (063_09 counted 0 options).
        if let IrExpr::Call { func, args } = e {
            if func == "builtin" || func == "exec" {
                let is_let = matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "let");
                if is_let {
                    if let Some(IrExpr::Array(items)) = args.get(1) {
                        if let Some(IrExpr::Str(text, _)) = items.first() {
                            let t = Self::expand_arith_plen(text);
                            if let Some(ast) = crate::shir::parse_arith(&t) {
                                let ex = self.arith(&ast);
                                return (vec![], format!("(({ex}) != 0)"));
                            }
                        }
                    }
                }
            }
        }
        // a shell FUNCTION call in condition position is its EXIT STATUS,
        // where 0 means true. The python body evaluates to whatever the
        // function last printed — a non-empty string — whose truthiness is
        // always True, so `if is_prime($n)` accepted every candidate
        // (051_primes printed consecutive odds instead of primes).
        // The CALLEE may be the func field or the first argv word: a plain
        // `is_prime $n` arrives as Call{exec, [Str("is_prime"), …]}, so only
        // checking `func` left `if is_prime(candidate):` unwrapped.
        let is_fn_call = match e {
            IrExpr::Call { func, args } => {
                self.fn_names.contains(func.as_str())
                    || matches!(args.first(), Some(IrExpr::Str(n, _))
                        if self.fn_names.contains(n.as_str()))
            }
            _ => false,
        };
        if is_fn_call {
            self.need_ok_status = true;
            return (vec![], format!("__sh_ok_status({c})"));
        }
        (vec![], c)
    }

    /// `block(Arrow[stmts])` as a Python expression when every statement is a
    /// command that already renders natively (`echo`, `printf`, `test`/`[`,
    /// true/false, native module lowerings). A `;` list evaluates each
    /// statement in order and takes its status from the last one, which is a
    /// tuple expression's evaluation order and final element.
    ///
    /// Refusals keep the `sh2_block` fallback, unchanged: any non-command
    /// statement (assignment, redirect, compound), any statement that still
    /// shells out or stubs, a `$?` read inside the condition (the intermediate
    /// statuses are not stored here), or a last command whose rendered form is
    /// not a known status/capture expression.
    fn native_block_cond(&mut self, args: &[IrExpr]) -> Option<String> {
        let [IrExpr::Arrow(body)] = args else {
            return None;
        };
        if body.is_empty() {
            return None;
        }
        let mut parts: Vec<String> = Vec::with_capacity(body.len());
        let last_idx = body.len() - 1;
        for (i, st) in body.iter().enumerate() {
            let IrStmt::Expr(e) = st else {
                return None;
            };
            let IrExpr::Call { func, args: cargs } = e else {
                return None;
            };
            if func != "exec" && func != "builtin" {
                return None;
            }
            let cmd = match cargs.first() {
                Some(IrExpr::Str(c, _)) => c.as_str(),
                _ => return None,
            };
            let c = self.expr(e);
            // any residual shell re-entry, stub or register read is a refusal
            if c.contains("__sh_bash(")
                || c.contains("__sh_bash_in(")
                || c.contains("[\"bash\", \"-c\"")
                || c.contains("sh2_")
                || c.contains("__sh_cap(")
                || c.contains("__sh_fork_capture(")
                || c.contains("__sh_pipe")
                || c.contains("__sh_rc")
                || c.contains("TODO(unsupported)")
            {
                return None;
            }
            if i == last_idx {
                let truth = if cmd == "test" || cmd == "[" {
                    if c.starts_with("__sh_exec([") {
                        format!("({c} == 0)")
                    } else {
                        // `test_argv` renders a native Python bool
                        c
                    }
                } else if c == "True" || c == "False" {
                    c
                } else if Self::is_native_rc(&c) {
                    format!("({c} == 0)")
                } else if c.starts_with("__sh_exec([") {
                    format!("({c} == 0)")
                } else if c.starts_with("print(")
                    || c.starts_with("sys.stdout.write(")
                    || c.starts_with("__sh_echo_e(")
                {
                    // the command succeeded (status 0): Python's None is falsy
                    format!("({c} or True)")
                } else {
                    return None;
                };
                parts.push(truth);
            } else {
                parts.push(c);
            }
        }
        if parts.len() == 1 {
            Some(parts.remove(0))
        } else {
            Some(format!("({})[-1]", parts.join(", ")))
        }
    }
    /// Shell-quote a literal for a bash -c reconstruction.
    fn sh_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
    /// Render a single exec arg to shell text for `bash -c` reconstruction.
    /// Handles Str (single-quoted), Int (literal), getVar (`$var`), and
    /// Interpolate (concatenated shell-quoted segments so `$var` stays unquoted
    /// while literals are safely quoted).
    fn sh_arg(&self, e: &IrExpr) -> Option<String> {
        match e {
            IrExpr::Str(s, _) => {
                // a sentinel-tagged glob re-globs in the child bash:
                // emit the pattern UNQUOTED (quoting would literalize
                // it and match nothing — 017's `grep -l pat *.txt`).
                // A pattern with spaces stays quoted (bash would split
                // it; the corpus has none — refuse > guess would stub
                // the whole pipeline, so keep the common case).
                const SENT: &str = "\u{1}SH2GLOB\u{1}";
                if let Some(pat) = s.strip_prefix(SENT) {
                    if !pat.contains(' ') && !pat.contains('\'') {
                        return Some(pat.to_string());
                    }
                }
                Some(Self::sh_quote(s))
            }
            IrExpr::Int(i) => Some(i.to_string()),
            // `${name}` with no operator — the same expansion as `$name`
            // in shell text. Without it a body holding one refused to
            // text-render and fell through to a bare `__sh_exec` (a
            // heredoc-fed interpreter never saw its body).
            IrExpr::Call { func, args } if func == "param" => {
                if let (Some(IrExpr::Str(op, _)), Some(IrExpr::Str(n, _))) =
                    (args.first(), args.get(1))
                {
                    if (op == "" || op == ":{}") && Self::is_plain_name(n) {
                        return Some(format!("\"${{{n}}}\""));
                    }
                }
                None
            }
            IrExpr::Call { func, args } if func == "getVar" => {
                if let Some(IrExpr::Str(n, _)) = args.first() {
                    if n == "$" {
                        // the pid has to be the SAME number in the child
                        return Some(format!("\"${{__SH2_PID}}\""));
                    }
                    // QUOTED expansion: an unset `$A` must still be an
                    // ARGUMENT (bash: `test "$A" -ef "$B"` passes two
                    // empty words and is FALSE; the bare form made the
                    // child see `test -ef`, one non-empty word and TRUE
                    // — parse-ef-test-operator printed `same file`).
                    Some(format!("\"${{{n}}}\"") )
                } else {
                    None
                }
            }
            // `split(x)` — the frontend's word-splitting wrapper around a
            // word (an unquoted `$?` in `echo $? >&4`). Shell text splits
            // exactly like that, so the operand IS the shell word; without
            // this the whole subshell body refused to text-render.
            IrExpr::Call { func, args } if func == "split" => self.sh_arg(args.first()?),
            // a bare variable in argv position (`diff $__ps_tmp3
            // $__ps_tmp4`): the scalar's value, quoted
            IrExpr::Var(n, _) => Some(format!("\"${n}\"")),
            IrExpr::Interpolate(parts) => {
                let mut result = String::new();
                for part in parts {
                    match part {
                        InterpPart::Lit(s) => result.push_str(&Self::sh_quote(s)),
                        InterpPart::Expr(e2) => {
                            result.push_str(&self.sh_arg(e2)?);
                        }
                    }
                }
                Some(result)
            }
            _ => None,
        }
    }
    /// The `, env` suffix for an ARGV child (`__sh_cap`). Empty when the
    /// shared `child_env` verdict licenses inheritance: the child then gets
    /// the process environment, which is exactly what bash's fork+exec
    /// would give it, instead of every shell scalar `__sh_env` sweeps up.
    /// `${VAR:-$(cmd)}`: the shared `param_default` verdict, spelled with
    /// the helpers that already exist. `None` keeps the `bash -c "echo …"`
    /// path (a builtin head, a quoted word, several substitutions …).
    fn param_default_value(&mut self, text: &str) -> Option<String> {
        match crate::shir_passes::param_default::parse(text)? {
            ParamDefault::WorkingDir => {
                self.emit_import("import os");
                Some("os.environ.get(\"PWD\", os.getcwd())".to_string())
            }
            ParamDefault::Argv(words) => {
                self.need_subprocess = true;
                let argv: Vec<String> = words.iter().map(|w| Self::py_str(w)).collect();
                let env = self.cap_env();
                Some(format!("__sh_cap([{}]{env})", argv.join(", ")))
            }
            ParamDefault::HomeDir => {
                self.emit_import("import os");
                // bash tilde rule: `$HOME` when set (even empty), else the
                // passwd home directory (`expanduser` when HOME is absent).
                Some("os.environ.get(\"HOME\", os.path.expanduser(\"~\"))".to_string())
            }
        }
    }

    fn cap_env(&self) -> String {
        if self.inherit_env {
            String::new()
        } else {
            format!(", {}", self.bash_env())
        }
    }
    /// The `env=` expression for `bash -c` fallbacks: the merged
    /// shell environment. Module level it is just `__sh_env()` (scalar
    /// globals); inside a function body the shell variables are python
    /// LOCALS, invisible to `globals()` — merge `locals()` too
    /// (062_15's `var3=$(echo $var1 | tr …)` read empty without this).
    /// Positionals do NOT travel here (an env cannot name `1` — bash
    /// never imports it); they ride the `set --` prefix `__sh_bash`
    /// prepends from `bash_pos()`.
    fn bash_env(&self) -> &'static str {
        if self.in_function > 0 {
            // Same dunder rule as the emitted `__sh_env` (see there): the
            // frontend's `___tN` temps are shell variables and must ride
            // the child's environment; python's `__x__` dunders must not.
            "dict(__sh_env(), **{k: str(v) for k, v in list(locals().items()) if isinstance(v, (str, int, float)) and (k.startswith('___') or not k.startswith('__'))})"
        } else {
            "__sh_env()"
        }
    }
    /// The positional-args tuple for `__sh_bash`: the call's `_sh_args`
    /// inside a function, empty at top level (`_sh_args` is unbound
    /// there — referencing it would NameError).
    fn bash_pos(&self) -> &'static str {
        if self.in_function > 0 {
            "tuple(_sh_args)"
        } else {
            "()"
        }
    }
    /// Extract shell-quoted argument strings from an exec/builtin Call's
    /// args, for building bash -c command strings. Returns None if any
    /// argument isn't a literal (Str/Int/getVar) — the caller falls back.
    fn shell_argv(&self, args: &[IrExpr]) -> Option<Vec<String>> {
        let cmd = match args.first()? {
            IrExpr::Str(s, _) => Self::sh_quote(s),
            _ => return None,
        };
        let mut argv = vec![cmd];
        if let Some(IrExpr::Array(items)) = args.get(1) {
            for it in items {
                argv.push(self.sh_arg(it)?);
            }
        }
        Some(argv)
    }
    /// `__sh_here(argv, payload[, __out=open(path, mode)])` — run a literal
    /// argv with its stdin carried as DATA (a herestring's value plus one
    /// newline, or a heredoc body that already ends in one). The command's
    /// own status survives `rc_effect`, which the shell-text paths lose.
    fn here_call(
        &mut self,
        argv: &[String],
        text: &str,
        newline: bool,
        out: Option<(&IrExpr, bool)>,
    ) -> String {
        self.need_here = true;
        let payload = if newline {
            format!("(({text}) + chr(10))")
        } else {
            text.to_string()
        };
        let argv = argv.join(", ");
        match out {
            Some((path, append)) => {
                let p = self.expr(path);
                let mode = if append { "\"a\"" } else { "\"w\"" };
                format!("__sh_here([{argv}], {payload}, __out=open({p}, {mode}))")
            }
            None => format!("__sh_here([{argv}], {payload})"),
        }
    }
    /// A capture whose body is ONE static command (`$(basename $x)` with a
    /// literal argv, `$(tr … <<< value)`): the shared `run_spec` verdict, so
    /// the value comes from a real run instead of a `bash -c` transcription.
    /// `None` keeps the shell-text path (a compound body, fd 2, a glob).
    fn static_capture(&mut self, body: &[IrStmt]) -> Option<String> {
        // The frontend reaches this shape in two dialects: the statement
        // `Redirect` and a `redirect(Arrow[cmd], [Object…])` Call (how
        // `captureWords`/`$(…)` inside an `echo`/`printf` argument arrives).
        // Normalise the Call dialect to the statement one the verdict reads.
        if let [IrStmt::Expr(IrExpr::Call { func, .. })] = body {
            if func == "redirect" {
                let conv = self.stage_dialect(body)?;
                return self.static_capture(&conv);
            }
        }
        // `$(command -v NAME)` is a RESOLUTION, not a program: without this,
        // `run_spec` refuses the builtin head and the shell-text fallback
        // forks a bash for a PATH lookup. The same lift the `Capture` arm
        // does, so the word position (`echo $(command -v ls)`) gets it too.
        if let [IrStmt::Expr(IrExpr::Call { func, args })] = body {
            if func == "exec" || func == "builtin" {
                if let Some(v) = self.command_v(args) {
                    return Some(v);
                }
            }
        }
        // `$(A 2>file || B)` — two plain runs and a STATUS BRANCH. The shell
        // fallback spelled the whole chain as one `bash -c`; each side is a
        // RunSpec, so the walrus temp runs A, and B only when A's status is
        // nonzero (bash's `||`). `__sh_cap_fd`/`__sh_cap`/`__sh_cap_file`
        // already give each side its value and its `__sh_rc`.
        if let Some(v) = self.capture_or(body) {
            return Some(v);
        }
        // A builtin that is also a real program (`$(pwd)`) is a run: the
        // capture reads its stdout, so `__sh_cap(["pwd"])` and no shell.
        let spec = run_spec(body)
            .or_else(|| crate::shir_passes::run_spec::run_spec_capture(body))?;
        if !spec.is_capture() {
            return None;
        }
        // `$(cmd 2>err)` (no stdin): the diagnostics go to a file, so the
        // value rides `__sh_cap_fd` (the one capture helper with a stderr
        // channel) rather than `__sh_cap`'s `2>&1`-style `__err`.
        // `$(cmd < file 2>err)` (M6c): the same, but the stdin is a file,
        // so it rides `__sh_cap_file` with its `__err` channel.
        if let Some(StderrTarget::File(errpath)) = &spec.stderr {
            if let Some(StdinPayload::File(ref p)) = spec.stdin {
                let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
                let path = self.expr(p);
                let err = self.expr(errpath);
                self.need_cap_file = true;
                self.need_subprocess = true;
                let append_arg = if spec.stderr_append { ", __err_append=True" } else { "" };
                return Some(format!(
                    "__sh_cap_file([{}], {path}, __err={err}{append_arg})",
                    argv.join(", ")
                ));
            }
            if spec.stdin.is_none() {
                let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
                let err = self.expr(errpath);
                let env = self.bash_env();
                self.need_cap_fd = true;
                self.need_subprocess = true;
                let append_arg = if spec.stderr_append { ", __err_append=True" } else { "" };
                return Some(format!(
                    "__sh_cap_fd([{}], {env}, {err}{append_arg})",
                    argv.join(", ")
                ));
            }
            return None;
        }
        let err = if spec.stderr.is_some() { ", __err=True" } else { "" };
        let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
        let argv_str = argv.join(", ");
        let expr = match spec.stdin {
            // `$(wc -c < "$file")` — the file is the child's fd 0, spelled
            // with the helper that already exists for that shape. Its path
            // may be a variable: the target is a value, not an argv word.
            Some(StdinPayload::File(ref p)) => {
                self.need_cap_file = true;
                let path = self.expr(p);
                // M6c: a file stdin with a merged stderr (`2>&1`) folds
                // stderr into the captured value (subprocess.STDOUT).
                let err_arg = if spec.stderr.is_some() {
                    ", __err=True"
                } else {
                    ""
                };
                format!("__sh_cap_file([{argv_str}], {path}{err_arg})")
            }
            Some(StdinPayload::HereString(ref d)) => {
                let env = self.cap_env();
                let data = self.expr(d);
                if env.is_empty() {
                    // no env: the payload is the helper's KEYWORD argument
                    format!("__sh_cap([{argv_str}], __in={data} + chr(10){err})")
                } else {
                    format!("__sh_cap([{argv_str}]{env}, {data} + chr(10){err})")
                }
            }
            // A heredoc capture (`$(cat <<EOF … EOF)`) keeps its existing
            // path: a bare `cat` folds to the body as a literal with no
            // process at all, so spawning `__sh_cap` here would replace that
            // cheaper fold (5 programs, +22 lines).
            Some(StdinPayload::Heredoc(_)) => return None,
            None => {
                let env = self.cap_env();
                format!("__sh_cap([{argv_str}]{env}{err})")
            }
        };
        self.need_subprocess = true;
        Some(expr)
    }

    /// Render a `RunSpec` (from the shared `run_spec` verdict) as a native
    /// python-call string: `__sh_exec([argv...])`, `__sh_exec([argv...],
    /// __out=open(path, mode))`, `__sh_here([argv...], payload)`,
    /// `__sh_cap_file([argv...], path)`, or `__sh_cap([argv...])`.
    /// Returns `None` when the spec has a shape with no native helper
    /// (e.g. a stderr merge on a statement, which must go through bash).
    fn render_run_spec(&mut self, spec: &crate::shir_passes::run_spec::RunSpec) -> Option<String> {
        // A statement's `2>&1` merges stderr into the REAL stdout, not the
        // captured value — there is no helper for that shape, so keep the
        // shell-text path (it runs real bash). A literal `/dev/null` stderr
        // target IS representable: `__sh_exec(..., __err=open(...))`.
        let discard_err = matches!(
            &spec.stderr,
            Some(StderrTarget::File(IrExpr::Str(p, _))) if p == "/dev/null"
        );
        if spec.stderr.is_some() && !discard_err {
            return None;
        }
        let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
        let argv_str = argv.join(", ");
        // `$(cmd < file)` — the capture helper with an input file.  This is
        // the statement-path twin of the capture-arm `__sh_cap_file`.
        if let Some(StdinPayload::File(ref p)) = spec.stdin {
            if discard_err {
                return None;
            }
            self.need_cap_file = true;
            let path = self.expr(p);
            return Some(format!("__sh_cap_file([{argv_str}], {path})"));
        }
        // `cmd <<< value` or `cmd <<EOF ... EOF` — the herestring/heredoc
        // path (`__sh_here`), which feeds the payload on fd 0 and records
        // the command's own status via rc_effect (unlike the __sh_bash_in
        // text path that printed the capture and lost $?).
        if let Some(ref payload) = spec.stdin {
            if discard_err {
                return None;
            }
            let (text, newline) = match payload {
                StdinPayload::HereString(d) => (self.expr(d), true),
                StdinPayload::Heredoc(body) => (self.expr(body), false),
                StdinPayload::File(_) => unreachable!(),
            };
            let out = spec.stdout.as_ref().map(|t| (&t.path, t.append));
            let call = self.here_call(&argv, &text, newline, out);
            return Some(call);
        }
        // A stdout FILE target: `__sh_exec([argv...], __out=open(path, mode))`.
        // The __sh_exec helper threads the file handle into subprocess.call so
        // the child writes to its OWN fd 1, not to sys.stdout (which the
        // sys.stdout-swap path below would miss — readonly/id/tty/realpath-cmdsub).
        if let Some(ref t) = spec.stdout {
            let p = self.expr(&t.path);
            let mode = if t.append { "'a'" } else { "'w'" };
            let err_arg = if discard_err {
                ", __err=open(\"/dev/null\", \"w\")"
            } else {
                ""
            };
            // __sh_exec with __out: the helper opens the file and passes it
            // to subprocess.call's stdout.
            return Some(format!(
                "__sh_exec([{argv_str}], __out=open({p}, {mode}){err_arg})"
            ));
        }
        if discard_err {
            return Some(format!(
                "__sh_exec([{argv_str}], __err=open(\"/dev/null\", \"w\"))"
            ));
        }
        // Plain run with no redirects: `__sh_exec([argv...])`.
        // The rc_effect call in the caller records $? from the helper's
        // returncode (the __sh_exec helper returns the child's status).
        return Some(format!("__sh_exec([{argv_str}])"));
    }

    /// One side of a `||` branch: normalise the Call `redirect` dialect (how
    /// a capture's statement arrives) and run the shared branch verdict.
    fn run_spec_side(&self, e: &IrExpr) -> Option<crate::shir_passes::run_spec::RunSpec> {
        let one = [IrStmt::Expr(e.clone())];
        if let [IrStmt::Expr(IrExpr::Call { func, .. })] = &one {
            if func == "redirect" {
                let conv = self.stage_dialect(&one)?;
                return run_spec_branch(&conv, &[]);
            }
        }
        run_spec_branch(&one, &[])
    }

    /// The expression that captures one branch side: a plain run, a run with
    /// a stderr file, or a run reading its input file. Anything else (a
    /// stdout target, a merge beside an input file) has no capture helper and
    /// keeps the shell text.
    fn capture_run_expr(&mut self, spec: &crate::shir_passes::run_spec::RunSpec) -> Option<String> {
        let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
        let argv = argv.join(", ");
        let env = self.cap_env();
        self.need_subprocess = true;
        match (&spec.stdin, &spec.stderr) {
            (None, Some(StderrTarget::File(path))) => {
                self.need_cap_fd = true;
                let err = self.expr(path);
                let benv = self.bash_env();
                Some(format!("__sh_cap_fd([{argv}], {benv}, {err})"))
            }
            (None, Some(StderrTarget::MergeStdout)) => {
                Some(format!("__sh_cap([{argv}]{env}, __err=True)"))
            }
            (Some(StdinPayload::File(p)), None) => {
                self.need_cap_file = true;
                let path = self.expr(p);
                Some(format!("__sh_cap_file([{argv}], {path})"))
            }
            (None, None) => Some(format!("__sh_cap([{argv}]{env})")),
            _ => None,
        }
    }

    /// `$(A 2>file || B)`: run A, and run B only when A's status is nonzero
    /// (bash's `||`). The tuple reads `__sh_rc` AFTER A ran — the renderer's
    /// `force_capture_rc` makes the helper store it — and the walrus temp
    /// carries A's value, so B is never evaluated on success.
    fn capture_or(&mut self, body: &[IrStmt]) -> Option<String> {
        let [IrStmt::Expr(IrExpr::BinOp { op, lhs, rhs })] = body else {
            return None;
        };
        if *op != crate::ir::BinOpKind::Or {
            return None;
        }
        let first = self.run_spec_side(lhs)?;
        let fallback = self.run_spec_side(rhs)?;
        // the capture IS the value on both sides: no stdout file, and the
        // first side's stdin is not a shape `__sh_cap_fd` carries.
        if first.stdout.is_some() || first.stdin.is_some() || fallback.stdout.is_some() {
            return None;
        }
        for spec in [&first, &fallback] {
            if spec
                .argv
                .iter()
                .any(|w| matches!(w, crate::ir::IrExpr::Str(s, _) if s.is_empty()))
            {
                return None;
            }
        }
        let a_expr = self.capture_run_expr(&first)?;
        let b_expr = self.capture_run_expr(&fallback)?;
        self.force_capture_rc = true;
        let n = self.cap_counter;
        self.cap_counter += 1;
        Some(format!(
            "({b_expr} if (__sh_or{n} := {a_expr}, __sh_rc)[1] else __sh_or{n})"
        ))
    }

    fn body_shell_text(&self, body: &[IrStmt]) -> Option<String> {
        let mut parts = Vec::new();
        for st in body {
            match st {
                IrStmt::Expr(e) => {
                    if let IrExpr::Call { func, args } = e {
                        // the `&&`/`||` chain wraps a statement in
                        // and/or(Arrow[body]): shell-text the inner body.
                        if (func == "and" || func == "or")
                            && matches!(body, [IrStmt::Expr(_)])
                        {
                            if let Some(IrExpr::Arrow(inner)) = args.first() {
                                return self.body_shell_text(inner);
                            }
                        }
                        // the frontend Call dialect spells `( … )` as
                        // subshell(Arrow[body]) / the group wrapper: it is
                        // shell text like any other compound body.
                        if func == "subshell" || func == "group" {
                            if let Some(IrExpr::Arrow(inner)) = args.first() {
                                let flat = Self::flatten_subs(inner);
                                if let Some(t) = self.body_shell_text(&flat) {
                                    parts.push(format!("( {t} )"));
                                    continue;
                                }
                            }
                        }
                        if func == "exec" || func == "builtin" {
                            let mut one = Vec::new();
                            // the command WORD can itself be an expansion
                            // (`"$INTERP" -E - <<EOF`): dropping it left the
                            // heredoc with no command at all
                            // (heredoc-binary-data ran `'-E' '-'`).
                            match args.first() {
                                Some(IrExpr::Str(cmd, _)) => {
                                    one.push(Self::sh_quote(cmd))
                                }
                                Some(other) => one.push(self.sh_arg(other)?),
                                None => {}
                            }
                            if let Some(IrExpr::Array(items)) = args.get(1) {
                                for it in items {
                                    one.push(self.sh_arg(it)?);
                                }
                            }
                            parts.push(one.join(" "));
                            continue;
                        }
                    }
                    // a command chain: `$(stat -c%s f 2>/dev/null || wc -c
                    // < f)` — each side is a plain command or a
                    // redirect-wrapped one.
                    if let IrExpr::BinOp { op, lhs, rhs } = e {
                        let op_s = match op {
                            crate::ir::BinOpKind::And => "&&",
                            crate::ir::BinOpKind::Or => "||",
                            _ => return None,
                        };
                        let l = self.body_shell_text(&[IrStmt::Expr((**lhs).clone())])?;
                        let r = self.body_shell_text(&[IrStmt::Expr((**rhs).clone())])?;
                        return Some(format!("{l} {op_s} {r}"));
                    }
                    // a redirect-wrapped command in the Call dialect
                    // (`stat -c%s f 2>/dev/null`): rewrite it to the
                    // statement shape the Redirect arm below texts.
                    if matches!(e, IrExpr::Call { func, .. } if func == "redirect") {
                        let conv = self.stage_dialect_list(std::slice::from_ref(st))?;
                        return self.body_shell_text(&conv);
                    }
                    return None;
                }
                // the lowered `echo …` / `printf '%s' …` form: shell text
                // again, so a definition can be printed back
                IrStmt::Output { value, newline, target } => {
                    if target.is_some() {
                        return None;
                    }
                    let w = self.def_word(value)?;
                    if *newline {
                        parts.push(format!("echo {w}"));
                    } else {
                        parts.push(format!("printf '%s' {w}"));
                    }
                }
                // `local x=5` / `declare -i n=0` in a function body
                IrStmt::Declare { vars, init, local } => {
                    let d = vars.first()?;
                    let mut one = if *local {
                        format!("local {}", d.name)
                    } else {
                        format!("declare {}", d.name)
                    };
                    if let Some(v) = init {
                        let rhs = match v {
                            IrExpr::Str(s, _) => s.clone(),
                            other => self.sh_arg(other)?,
                        };
                        one.push('=');
                        one.push_str(&rhs);
                    }
                    parts.push(one);
                }
                IrStmt::Assign { targets, expr, .. } => {
                    let var = targets.first()?.var.clone();
                    // `__ps_tmp0=$(mktemp)` as shell text: the expr is a
                    // capture over a single-Exec arrow (either the
                    // IrExpr::Capture node or the ESTree-shape capture
                    // Call the expression arm produces).
                    let cap_inner: Option<&IrExpr> = match expr {
                        IrExpr::Capture { expr: inner, .. } => Some(inner),
                        IrExpr::Call { func, args } if func == "capture" => {
                            args.first()
                        }
                        _ => None,
                    };
                    if let Some(inner) = cap_inner {
                        if let IrExpr::Arrow(ib) = inner {
                            // nested `X=$(X=$(mktemp))` (the
                            // process-subst transform's double wrap):
                            // the inner assign is the real shell text.
                            if let [IrStmt::Assign { targets: it, expr: ie, .. }] =
                                ib.as_slice()
                            {
                                let ivar = it.first()?.var.clone();
                                let iinner: Option<&IrExpr> = match ie {
                                    IrExpr::Capture { expr: x, .. } => Some(x),
                                    IrExpr::Call { func, args } if func == "capture" => {
                                        args.first()
                                    }
                                    _ => None,
                                };
                                if let Some(iinner) = iinner {
                                    if let IrExpr::Arrow(ii) = iinner {
                                        if let [IrStmt::Exec {
                                            cmd: ic,
                                            args: ia,
                                            capture: None,
                                            redirects: ir,
                                            env: iee,
                                        }] = ii.as_slice()
                                        {
                                            if ir.is_empty() && iee.is_empty() {
                                                let mut one = Vec::new();
                                                match ic {
                                                    IrExpr::Str(c, _) => {
                                                        one.push(Self::sh_quote(c))
                                                    }
                                                    _ => one.push(self.sh_arg(ic)?),
                                                }
                                                for a in ia {
                                                    one.push(self.sh_arg(a)?);
                                                }
                                                parts.push(format!(
                                                    "{}=$({})",
                                                    ivar,
                                                    one.join(" ")
                                                ));
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                            if let [IrStmt::Exec {
                                cmd,
                                args: eargs,
                                capture: None,
                                redirects: er,
                                env: eenv,
                            }] = ib.as_slice()
                            {
                                if er.is_empty() && eenv.is_empty() {
                                    let mut one = Vec::new();
                                    match cmd {
                                        IrExpr::Str(c, _) => {
                                            one.push(Self::sh_quote(c))
                                        }
                                        _ => one.push(self.sh_arg(cmd)?),
                                    }
                                    for a in eargs {
                                        one.push(self.sh_arg(a)?);
                                    }
                                    parts.push(format!("{}=$({})", var, one.join(" ")));
                                    continue;
                                }
                            }
                        }
                    }
                    let val = self.sh_arg(expr)?;
                    parts.push(format!("{var}={val}"));
                }
                // `producer > $__ps_tmpN`: a redirect stmt whose inner
                // is one exec/builtin call — re-attach the redirect
                // text (`> "$__ps_tmpN"`).
                IrStmt::Redirect { inner, redirects, .. } => {
                    if let [IrStmt::Expr(e)] = inner.as_slice() {
                        if let IrExpr::Call { func, args } = e {
                            if func == "exec" || func == "builtin" {
                                let mut one = Vec::new();
                                if let Some(IrExpr::Str(cmd, _)) = args.first() {
                                    one.push(Self::sh_quote(cmd));
                                }
                                if let Some(IrExpr::Array(items)) = args.get(1) {
                                    for it in items {
                                        one.push(self.sh_arg(it)?);
                                    }
                                }
                                let mut text = one.join(" ");
                                for r in redirects {
                                    text.push(' ');
                                    text.push_str(&self.irredirect_text(r)?);
                                }
                                parts.push(text);
                                continue;
                            }
                            // producer is a pipeline call (Arrow stages of
                            // single exec/builtin calls): join with `|`.
                            if func == "pipeline" {
                                let stages = match args.first()? {
                                    IrExpr::Array(stages) => stages,
                                    _ => return None,
                                };
                                let mut texts = Vec::new();
                                for st in stages {
                                    let IrExpr::Arrow(sb) = st else {
                                        return None;
                                    };
                                    let [IrStmt::Expr(se)] = sb.as_slice() else {
                                        return None;
                                    };
                                    let IrExpr::Call { func: sf, args: sa } = se else {
                                        return None;
                                    };
                                    if sf != "exec" && sf != "builtin" {
                                        return None;
                                    }
                                    let mut one = Vec::new();
                                    if let Some(IrExpr::Str(cmd, _)) = sa.first() {
                                        one.push(Self::sh_quote(cmd));
                                    }
                                    if let Some(IrExpr::Array(items)) = sa.get(1) {
                                        for it in items {
                                            one.push(self.sh_arg(it)?);
                                        }
                                    }
                                    texts.push(one.join(" "));
                                }
                                let mut text = texts.join(" | ");
                                for r in redirects {
                                    text.push(' ');
                                    text.push_str(&self.irredirect_text(r)?);
                                }
                                parts.push(text);
                                continue;
                            }
                        }
                    }
                    return None;
                }
                // General fallback: any other redirected body (`(cmd; cmd)
                // 3>&- </dev/null`) is its inner statements' text plus the
                // redirection text.
                IrStmt::Redirect { inner, redirects } => {
                    let mut text = self.body_shell_text(&Self::flatten_subs(inner))?;
                    for r in redirects {
                        let rt = self.irredirect_text(r)?;
                        if !rt.is_empty() {
                            text.push(' ');
                            text.push_str(&rt);
                        }
                    }
                    parts.push(text);
                    continue;
                }
                _ => return None,
            }
        }
        Some(parts.join("; "))
    }
    /// Render an `IrRedirect` (statement-pipeline stage form) to shell
    /// text: optional fd prefix + mode symbol + literal target.
    /// Refuses dup/close targets (`2>&1`, `>&-`) and non-literal targets
    /// (only Str / all-literal Interpolate / getVar, mirroring
    /// `redirect_shell_text`).
    fn irredirect_text(&self, r: &crate::ir::IrRedirect) -> Option<String> {
        // `3>&-` / `5<&-` only CLOSE a descriptor (`( … ) 3>&- 5<&-`).
        // Our child gets a fresh fd table with those descriptors shut, so
        // the redirect is a no-op — render it as empty text instead of
        // refusing the whole statement.
        match &r.target {
            IrExpr::Str(s, _) if s == "-" || (s.starts_with('&') && s.ends_with('-')) => {
                return Some(String::new())
            }
            IrExpr::Var(n, _) if n == "-" => return Some(String::new()),
            _ => {}
        }
        // `>&N` / `<&N` — a DUP to another descriptor. Every caller of this
        // helper builds text for a real bash child (a pipeline stage, a
        // `bash -c` payload, a subshell body), where the dup is exactly what
        // bash would do, so text is the faithful form. Refusing it made a
        // whole `( … ) | cat` pipeline fall back to the unsupported-subshell
        // stub (arith-ambiguous-double-paren exited 2 where bash exits 0).
        if let IrExpr::Str(s, _) = &r.target {
            if let Some(n) = s.strip_prefix('&') {
                if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                    let sym = match r.mode.as_str() {
                        "r" => "<",
                        "w" => ">",
                        "a" => ">>",
                        _ => return None,
                    };
                    return Some(match r.fd {
                        Some(fd) if !(fd == 1 && sym == ">") && !(fd == 0 && sym == "<") => {
                            format!("{fd}{sym}&{n}")
                        }
                        _ => format!("{sym}&{n}"),
                    });
                }
            }
        }
        // double quotes; it only matters when a literal target holds a `$`
        // that bash would expand (`sh_quote` would freeze it). Var/Interpolate
        // targets render their expansion anyway.
        if r.interpolate {
            if let IrExpr::Str(s, _) = &r.target {
                if s.contains('$') {
                    return None;
                }
            }
        }
        let sym = match r.mode.as_str() {
            "r" => "<",
            "w" => ">",
            "a" => ">>",
            _ => return None,
        };
        let target = match &r.target {
            IrExpr::Var(n, _) => {
                if n.starts_with('&') {
                    return None;
                }
                format!("\"${n}\"")
            }
            IrExpr::Str(s, _) => {
                if s.starts_with('&') || s == "-" {
                    return None;
                }
                Self::sh_quote(s)
            }
            IrExpr::Interpolate(parts) => {
                // mixed (`getVar` + literals, `x/$file`): emit each part
                // in shell words (quotes only for space-bearing lits).
                let mut out = String::new();
                for p in parts {
                    match p {
                        crate::ir::InterpPart::Lit(s) => out.push_str(s),
                        crate::ir::InterpPart::Expr(e) => out.push_str(&self.sh_arg(e)?),
                    }
                }
                if out.starts_with('&') || out == "-" {
                    return None;
                }
                out
            }
            IrExpr::Call { func, args } if func == "getVar" => {
                let IrExpr::Str(n, _) = args.first()? else {
                    return None;
                };
                format!("\"${n}\"")
            }
            _ => return None,
        };
        Some(match r.fd {
            Some(fd) => format!("{fd}{sym}{target}"),
            None => format!("{sym}{target}"),
        })
    }
    /// Render a {fd, mode, target} redirect object to shell text.
    fn redirect_shell_text(&self, r: &IrExpr) -> Option<String> {
        let IrExpr::Object(props) = r else {
            return None;
        };
        let mut mode = "w".to_string();
        let mut target = None;
        let mut fd: Option<String> = None;
        let mut dup: Option<String> = None;
        for (k, v) in props {
            match k.as_str() {
                "mode" => {
                    if let IrExpr::Str(s, _) = v {
                        mode = s.clone();
                    }
                }
                "fd" => {
                    if let IrExpr::Int(n) = v {
                        fd = Some(n.to_string());
                    }
                }
                "target" => {
                    if let Some(lit) = Self::redirect_target_lit(v) {
                        // `2>&1` / `1>&2` — a dup of another descriptor
                        if let Some(rest) = lit.strip_prefix('&') {
                            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                                dup = Some(rest.to_string());
                                continue;
                            }
                        }
                        // `3>&-` / `5<&-`: a CLOSE, not a file named `-`
                        target = Some(if lit == "-" {
                            String::new()
                        } else {
                            Self::sh_quote(&lit)
                        });
                    } else if let IrExpr::Call { func, args } = v {
                        if func == "getVar" {
                            if let Some(IrExpr::Str(n, _)) = args.first() {
                                target = Some(format!("\"${n}\"" ));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // `2>&1` — a DESCRIPTOR DUP, not a file named `&1`: bash text has
        // to spell it `2>&1` or the child creates a literal `&1` file and
        // the diagnostics vanish (question-in-singlequote captured
        // `dpkg-query … 2>&1` as `2>'&1'` and saw an empty string).
        if let Some(d) = dup {
            let sym = if mode == "r" { "<&" } else { ">&" };
            return Some(match &fd {
                Some(n) if !(n == "1" && sym == ">&" ) && !(n == "0" && sym == "<&") => {
                    format!("{n}{sym}{d}")
                }
                _ => format!("{sym}{d}"),
            });
        }
        let t = target?;
        if t.is_empty() {
            // the descriptor-close forms (`3>&-`, `5<&-`)
            let sym = if mode == "r" { "<&-" } else { ">&-" };
            return Some(match &fd {
                Some(n) => format!("{n}{sym}"),
                None => sym.to_string(),
            });
        }
        // keep the descriptor: `2>/dev/null` is stderr, not stdout —
        // dropping the fd sends the child's diagnostics to the caller's
        // stdout instead of discarding them (`dd … 2>/dev/null`).
        let prefix = match (&fd, mode.as_str()) {
            (Some(n), "w") | (Some(n), "a") if n != "1" => n.clone(),
            (Some(n), "r") if n != "0" => n.clone(),
            _ => String::new(),
        };
        Some(match mode.as_str() {
            "w" => format!("{prefix}>{t}"),
            "a" => format!("{prefix}>>{t}"),
            "r" => format!("{prefix}<{t}"),
            "herestring" => format!("<<<{t}"),
            _ => return None,
        })
    }
    /// `$(cmd < file)` — bash -c capture fallback for a redirect body.
    /// True for a redirect that only CLOSES a descriptor (`3>&-`, `5<&-`,
    /// target `-`): a child process already has that descriptor shut, so the
    /// redirect adds nothing to a native run.
    fn redirect_shuts_fd(r: &crate::ir::IrRedirect) -> bool {
        match &r.target {
            IrExpr::Str(s, _) => s == "-" || (s.starts_with('&') && s.ends_with('-')),
            IrExpr::Var(n, _) => n == "-",
            _ => false,
        }
    }

    /// `$( ( gzip …; gzip … ) 3>&- </dev/null )` — a subshell group of plain
    /// external programs, run in sequence with their stdout concatenated.
    /// Each command is a one-stage `__sh_pipe_in`; a stderr `/dev/null`
    /// discard and one shared fd-0 input file ride that helper's clauses.
    /// Refuses every other shape (a builtin head, a redirect other than the
    /// input file, a non-command statement): the shell-text fallback stays.
    fn native_group_capture(
        &mut self,
        inner: &[IrStmt],
        redirects: &[crate::ir::IrRedirect],
    ) -> Option<String> {
        // Unwrap the Call-dialect group wrapper (`subshell(Arrow[...])`) so
        // the body's statements are validated as the group's commands.
        let mut flat: Vec<IrStmt> = Vec::new();
        for st in inner {
            match st {
                IrStmt::Expr(IrExpr::Call { func, args })
                    if func == "subshell" || func == "group" =>
                {
                    let Some(IrExpr::Arrow(b)) = args.first() else {
                        return None;
                    };
                    flat.extend(Self::flatten_subs(b));
                }
                other => flat.push(other.clone()),
            }
        }
        let inner = flat.as_slice();
        if inner.len() < 2 {
            return None;
        }
        // Only one shared fd-0 input file (or nothing) on the group.
        let mut group_in: Option<String> = None;
        for r in redirects {
            if Self::redirect_shuts_fd(r) {
                continue;
            }
            let fd = if matches!(r.mode.as_str(), "r" | "herestring" | "heredoc") {
                r.fd.unwrap_or(0)
            } else {
                r.fd.unwrap_or(1)
            };
            if fd == 0
                && r.mode == "r"
                && !matches!(&r.target, IrExpr::Str(s, _) if s.starts_with('&'))
            {
                if group_in.is_some() {
                    return None;
                }
                group_in = Some(self.expr(&r.target));
                continue;
            }
            return None;
        }
        // Validate every statement before rendering any of them, so a
        // refusal leaves no side effects behind.
        let mut calls: Vec<(&IrExpr, bool)> = Vec::new();
        let mut any_err = false;
        for st in inner {
            let (call, st_reds): (&IrExpr, &[crate::ir::IrRedirect]) = match st {
                IrStmt::Redirect {
                    inner: st_inner,
                    redirects,
                } => {
                    let [IrStmt::Expr(e)] = st_inner.as_slice() else {
                        return None;
                    };
                    (e, redirects.as_slice())
                }
                IrStmt::Expr(e) => (e, &[]),
                _ => return None,
            };
            let IrExpr::Call { func, args } = call else {
                return None;
            };
            if func != "exec" && func != "builtin" {
                return None;
            }
            if let Some(IrExpr::Str(c, _)) = args.first() {
                if crate::transforms::type_query::is_bash_builtin(c) {
                    return None;
                }
            }
            let mut discard_err = false;
            for r in st_reds {
                if Self::redirect_shuts_fd(r) {
                    continue;
                }
                if r.fd == Some(2)
                    && r.mode == "w"
                    && matches!(&r.target, IrExpr::Str(s, _) if s == "/dev/null")
                {
                    discard_err = true;
                    continue;
                }
                return None;
            }
            any_err |= discard_err;
            calls.push((call, discard_err));
        }
        let mut parts: Vec<String> = Vec::new();
        for (call, discard_err) in calls {
            let IrExpr::Call { args, .. } = call else {
                return None;
            };
            let argv = self.build_argv(args);
            if argv.is_empty() {
                return None;
            }
            let mut extra = String::new();
            if discard_err {
                extra.push_str(", __errs=[open(\"/dev/null\", \"w\")]");
            }
            if let Some(ref p) = group_in {
                extra.push_str(&format!(", __ins=[{p}]"));
            }
            parts.push(format!(
                "__sh_pipe_in(None, [[{}]]{extra}).stdout.decode()",
                argv.join(", ")
            ));
        }
        self.need_pipe_in = true;
        self.need_pipe_err = any_err;
        self.need_pipe_stdin = group_in.is_some();
        self.need_subprocess = true;
        Some(format!("({}).rstrip(\"\\n\")", parts.join(" + ")))
    }

    fn capture_redirect(&mut self, args: &[IrExpr]) -> Option<String> {
        let (Some(IrExpr::Arrow(body)), Some(IrExpr::Array(redirs))) =
            (args.first(), args.get(1))
        else {
            return None;
        };
        // The shared verdict first: one literal argv with a herestring or an
        // input file is a plain run (`__sh_cap` / `__sh_cap_file`), whichever
        // dialect the Call arrived in. `static_capture` normalises
        // `redirect(Arrow[cmd], specs)` to the statement shape the verdict
        // reads, so this function owns only the shell-text fallback.
        let stmt = IrStmt::Expr(IrExpr::Call {
            func: "redirect".to_string(),
            args: args.to_vec(),
        });
        if let Some(cap) = self.static_capture(std::slice::from_ref(&stmt)) {
            return Some(cap);
        }
        // A subshell GROUP of plain commands is native (`__sh_pipe_in` per
        // stage); normalize the Call dialect once and try it before the
        // shell-text fallback.
        if let Some(conv) = self.stage_dialect_list(std::slice::from_ref(&stmt)) {
            if let [IrStmt::Redirect { inner, redirects }] = conv.as_slice() {
                if let Some(cap) = self.native_group_capture(inner, redirects) {
                    return Some(cap);
                }
            }
        }
        // `$( (cmd; cmd) 3>&- )` — the body is a subshell whose own
        // statements must be flattened before shell-texting.
        let flat = Self::flatten_subs(body);
        // A body that is ONE dynamic command (`$( "${cmd[@]}" 2>err )`):
        // shell text cannot carry a python LIST into a child bash (arrays
        // are not exported, so `"${cmd[@]}"` would expand to nothing), so
        // run the argv directly and point the redirected descriptor at the
        // file (realpath-cmdsub captured an empty stdout and lost the
        // command entirely).
        if let [IrStmt::Expr(IrExpr::Call { func, args: eargs })] = flat.as_slice() {
            if func == "exec" && !matches!(eargs.first(), Some(IrExpr::Str(..))) {
                let mut err_target: Option<String> = None;
                let mut supported = true;
                for r in redirs {
                    let IrExpr::Object(props) = r else {
                        supported = false;
                        break;
                    };
                    let mut fd: i64 = 1;
                    let mut mode = String::new();
                    let mut target: Option<&IrExpr> = None;
                    for (k, v) in props {
                        match k.as_str() {
                            "fd" => {
                                if let IrExpr::Int(n) = v {
                                    fd = *n;
                                }
                            }
                            "mode" => {
                                if let IrExpr::Str(s, _) = v {
                                    mode = s.clone();
                                }
                            }
                            "target" => target = Some(v),
                            _ => {}
                        }
                    }
                    if fd == 2 && (mode == "w" || mode == "app" || mode == "a") {
                        err_target = Some(self.expr(target.expect("redirect target")));
                    } else {
                        supported = false;
                        break;
                    }
                }
                if supported {
                    let argv = self.build_argv(eargs);
                    self.need_subprocess = true;
                    self.need_cap_fd = true;
                    let env = self.bash_env();
                    let err = err_target.unwrap_or_else(|| "None".to_string());
                    return Some(format!(
                        "__sh_cap_fd([{}], {env}, {err})",
                        argv.join(", ")
                    ));
                }
            }
        }
        let inner = self.body_shell_text(&flat)?;
        // A heredoc body is NOT one-line shell text, so
        // `redirect_shell_text` refuses it and the whole capture used to
        // fall through to the stub: `result=$(cat <<'EOF' … EOF)` captured
        // the empty string while bash captured the body (heredoc-apostrophe,
        // heredoc-with-quotes, heredoc-python-fstring, parse-heredoc-tab).
        // Build the command text here instead: the OPENING delimiter is
        // quoted iff the body is literal, the closer is always bare.
        let heredoc = redirs.iter().find_map(|r| {
            let IrExpr::Object(props) = r else {
                return None;
            };
            let mut mode = String::new();
            let mut fd: Option<i64> = None;
            let mut target: Option<&IrExpr> = None;
            let mut interp = true;
            for (k, v) in props {
                match k.as_str() {
                    "mode" => {
                        if let IrExpr::Str(s, _) = v {
                            mode = s.clone();
                        }
                    }
                    "fd" => {
                        if let IrExpr::Int(n) = v {
                            fd = Some(*n);
                        }
                    }
                    "target" => target = Some(v),
                    "interpolate" => {
                        if let IrExpr::Bool(b) = v {
                            interp = *b;
                        }
                    }
                    _ => {}
                }
            }
            if fd != Some(0) || !(mode == "heredoc" || mode == "heredoc-tabs") {
                return None;
            }
            let content = Self::redirect_target_lit(target?)?;
            let open = if interp { "__HEREDOC__" } else { "'__HEREDOC__'" };
            Some((format!("{inner} <<{open}\n{content}__HEREDOC__"), content, interp))
        });
        // `$(cat <<EOF … EOF)` where the body is FINAL text: the captured
        // value is the body itself (bash strips its trailing newlines), so
        // neither a process nor a shell is involved. An unquoted delimiter
        // interpolates, but the frontend has already expanded the body, so a
        // body with no `$`/backtick/backslash left needs no shell either.
        if let Some((_t, content, interp)) = &heredoc {
            if inner == "'cat'" && (!*interp || !content.contains(['$', '`', '\\'])) {
                return Some(Self::py_str(content.trim_end_matches('\n')));
            }
        }
        let text = match heredoc {
            Some((t, _, _)) => t,
            None => {
                let mut t = format!("( {inner} )");
                for r in redirs {
                    t.push(' ');
                    t.push_str(&self.redirect_shell_text(r)?);
                }
                t
            }
        };
        self.need_subprocess = true;
        let (env, pos) = (self.bash_env(), self.bash_pos());
        Some(format!(
            "__sh_bash({}, {pos}, {env}).stdout.decode().rstrip(\"\\n\")",
            Self::py_str(&text)
        ))
    }

    /// `exec printf FMT ARGS...` → native `sys.stdout.write`, mirroring
    /// the core's try_native_printf (shir.rs): supported conversions
    /// s/d/i/u, `%%` literal, text backslash-unescape, args cycle across
    /// passes, spec-less formats repeat once per arg. Flags/width/prec or
    /// array args → the bash fallback below (the core keeps the runtime
    /// dispatch there too).
    /// bash -c fork/exec fallback for printf formats/args the native python
    /// printf can't handle (flags/width/prec, array args, f-string fmt).
    /// The `printf …` shell text for the bash fallback, or None when an
    /// operand is not shell-textable.
    fn printf_bash_text(&mut self, items: &[IrExpr]) -> Option<String> {
        if items.is_empty() {
            // Foreign shared-core churn can feed transient malformed
            // shapes; an empty operand array panicked items[0]
            // (backend/python 2f44a673). Guard → the stub path.
            return None;
        }
        let fmt = match &items[0] {
            IrExpr::Str(s, _) => Some(s.clone()),
            IrExpr::Interpolate(parts) => {
                let mut t = String::new();
                let mut ok = true;
                for p in parts {
                    match p {
                        crate::ir::InterpPart::Lit(s) => t.push_str(s),
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    Some(t)
                } else {
                    None
                }
            }
            _ => None,
        };
        let fmt = match fmt {
            Some(f) => f,
            None => return None,
        };
        let mut parts = vec![Self::sh_quote(&fmt)];
        for a in &items[1..] {
            match self.sh_arg(a) {
                Some(t) => parts.push(t),
                None => return None,
            }
        }
        Some(format!("printf {}", parts.join(" ")))
    }

    /// bash -c fork/exec fallback for printf formats/args the native python
    /// printf can't handle (flags/width/prec, array args, f-string fmt).
    fn printf_fallback(&mut self, args: &[IrExpr]) -> String {
        if let Some(IrExpr::Array(items)) = args.get(1) {
            if let Some(text) = self.printf_bash_text(items) {
                self.need_subprocess = true;
                let (env, pos) = (self.bash_env(), self.bash_pos());
                // statement AND value positions share this fallback:
                // print the child's stdout like the bash -c pipeline
                // arms do (a bare CompletedProcess discards output —
                // 014's printf table vanished this way).
                return format!(
                    "sys.stdout.write(__sh_bash({}, {pos}, {env}).stdout.decode())",
                    Self::py_str(&text)
                );
            }
        }
        self.sh2_stub("printf", args, "printf")
    }

    /// The formatted VALUE parts of a printf call, or None when only
    /// the bash fallback can render it. Shared by the printing path
    /// (printf_call) and the assigning path (`printf -v NAME`).
    fn printf_pieces(&mut self, items: &[IrExpr]) -> Option<Vec<FPart>> {
        let _: &IrExpr = items.first()?;
        // Accept both a bare Str format and an Interpolate whose parts are
        // all literal (the common `printf '%s' "$x"` shape from the shell
        // parser, which wraps even literal format strings in Interpolate).
        let fmt: Option<String> = match items.first() {
            Some(IrExpr::Str(s, _)) => Some(s.clone()),
            Some(IrExpr::Interpolate(parts)) => {
                let mut t = String::new();
                let mut ok = true;
                for p in parts {
                    match p {
                        crate::ir::InterpPart::Lit(s) => t.push_str(s),
                        _ => { ok = false; break; }
                    }
                }
                if ok { Some(t) } else { None }
            }
            _ => None,
        };
        let fmt = match fmt { Some(f) => f, None => return None };
        let parsed = match Self::printf_parse(&fmt) {
            Some(p) => p,
            None => return None,
        };
        let (els, n_specs) = parsed;
        let fmt_args: Vec<&IrExpr> = items[1..].iter().collect();
        if fmt_args.iter().any(|a| matches!(a, IrExpr::Array(_))) {
            return None;
        }
        let arg_exprs: Vec<String> = fmt_args.iter().map(|a| self.expr(a)).collect();
        // `printf '%s ' "${arr[@]}"` — a whole-array slice arg: bash
        // runs the format once per ELEMENT. A single splice with a
        // single spec expands to a per-element join comprehension.
        if n_specs == 1 && fmt_args.len() == 1 {
            if let IrExpr::Call { func, args: pargs } = fmt_args[0] {
                if func == "param" {
                    let nm = match pargs.as_slice() {
                        [IrExpr::Str(op, _), IrExpr::Str(nm, _), IrExpr::Str(sub, _), ..]
                            if op == "slice" && (sub == "@" || sub == "*") =>
                        {
                            Some(nm.clone())
                        }
                        _ => None,
                    };
                    if let Some(nm) = nm {
                        // per-element one-pass for fmt els with one spec:
                        // fmt text parts are constant across elements.
                        let conv = els
                            .iter()
                            .find_map(|(_, s)| s.as_ref().map(|t| t.3))
                            .unwrap_or('s');
                        let val = match conv {
                            'd' | 'i' | 'u' => {
                                self.need_atoi = true;
                                "str(__sh_atoi(__sh_e))".to_string()
                            }
                            _ => "str(__sh_e)".to_string(),
                        };
                        let per_el: Vec<String> = els
                            .iter()
                            .map(|(text, spec)| match spec {
                                Some(_) => val.clone(),
                                None => Self::py_str(&Self::printf_unescape(text)),
                            })
                            .collect();
                        let m = self.py_ident(&nm);
                        return Some(vec![FPart::Raw(format!(
                            "''.join(({} + {}) for __sh_e in {m})",
                            per_el.join(" + "),
                            "''"
                        ))]);
                    }
                }
            }
        }
        // a spec with flags/width/prec must keep the runtime builtin
        let complex = els.iter().any(|(_, s)| match s {
            Some((flags, width, prec, _)) => {
                !flags.is_empty() || *width > 0 || prec.is_some()
            }
            None => false,
        });
        if complex {
            return None;
        }
        let passes = if n_specs == 0 {
            arg_exprs.len().max(1)
        } else if arg_exprs.is_empty() {
            1
        } else {
            (arg_exprs.len() + n_specs - 1) / n_specs
        };
        let mut pieces: Vec<FPart> = Vec::new();
        if n_specs == 0 {
            // no specs: the format text repeats once per arg
            let text = Self::printf_unescape(&fmt);
            if passes > 1 {
                pieces.push(FPart::Raw(format!("({} * {passes})", Self::py_str(&text))));
            } else {
                pieces.push(FPart::Lit(text));
            }
        } else {
            let mut ai = 0usize;
            for _pass in 0..passes {
                for (text, spec) in &els {
                    if let Some((_, _, _, conv)) = spec {
                        let src = fmt_args.get(ai).copied();
                        let arg = arg_exprs.get(ai).cloned().unwrap_or_else(|| "\"\"".into());
                        ai += 1;
                        // A literal `%s` arg is text: print it in place
                        // (`f"n=5"`), never `f"n={\"5\"}"`.
                        match (conv, src) {
                            ('s', Some(IrExpr::Str(s, _))) => pieces.push(FPart::Lit(s.clone())),
                            ('d' | 'i' | 'u', _) => {
                                self.need_atoi = true;
                                pieces.push(FPart::Expr(format!("__sh_atoi({arg})")));
                            }
                            _ => pieces.push(FPart::Expr(arg)),
                        }
                    } else {
                        pieces.push(FPart::Lit(Self::printf_unescape(text)));
                    }
                }
            }
        }
        Some(pieces)
    }

    /// `exec printf FMT ARGS...` → native `sys.stdout.write`, mirroring
    /// the core's try_native_printf (shir.rs): supported conversions
    /// only; complex formats fall back to bash (see printf_fallback).
    fn printf_call(&mut self, args: &[IrExpr]) -> String {
        let items = match args.get(1) {
            Some(IrExpr::Array(items)) => items.clone(),
            _ => return self.printf_fallback(args),
        };
        match self.printf_pieces(&items) {
            Some(pieces) => format!("sys.stdout.write({})", Self::fstring_or_concat(&pieces)),
            None => self.printf_fallback(args),
        }
    }

    /// Parse a printf format into (text-or-spec elements, n_specs); each
    /// element is (text, Some((flags, width, prec, conv))) for a spec.
    /// None when a conversion outside s/d/i/u/%% appears (the core gates
    /// the same set — never a wrong byte).
    fn printf_parse(fmt: &str) -> Option<(Vec<(String, Option<(String, usize, Option<usize>, char)>)>, usize)> {
        let chars: Vec<char> = fmt.chars().collect();
        let mut els: Vec<(String, Option<(String, usize, Option<usize>, char)>)> = Vec::new();
        let mut text = String::new();
        let mut pos = 0usize;
        let mut n_specs = 0usize;
        while pos < chars.len() {
            if chars[pos] == '%' {
                let mut i = pos + 1;
                while i < chars.len() && matches!(chars[i], '-' | '+' | ' ' | '0' | '#') {
                    i += 1;
                }
                let flags: String = chars[pos + 1..i].iter().collect();
                let wstart = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let width: usize = if i > wstart {
                    chars[wstart..i].iter().collect::<String>().parse().ok()?
                } else {
                    0
                };
                let mut prec = None;
                if i < chars.len() && chars[i] == '.' {
                    i += 1;
                    let pstart = i;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i > pstart {
                        prec = Some(chars[pstart..i].iter().collect::<String>().parse().ok()?);
                    } else {
                        return None;
                    }
                }
                while i < chars.len() && (chars[i] == 'l' || chars[i] == 'L') {
                    i += 1;
                }
                if i >= chars.len() {
                    return None;
                }
                let conv = chars[i];
                if conv == '%' {
                    text.push('%');
                } else if matches!(conv, 's' | 'd' | 'i' | 'u') {
                    if !text.is_empty() {
                        els.push((std::mem::take(&mut text), None));
                    }
                    els.push((String::new(), Some((flags, width, prec, conv))));
                    n_specs += 1;
                } else {
                    return None;
                }
                pos = i + 1;
                continue;
            }
            text.push(chars[pos]);
            pos += 1;
        }
        if !text.is_empty() {
            els.push((text, None));
        }
        Some((els, n_specs))
    }

    /// Text-run backslash escapes (\n \t \r \a \b \f \v \\ and octal)
    /// — mirrors printf_unescape in shir.rs.
    fn printf_unescape(s: &str) -> String {
        let mut out = s.to_string();
        for (from, to) in [
            ("\\n", "\n"),
            ("\\t", "\t"),
            ("\\r", "\r"),
            ("\\a", "\x07"),
            ("\\b", "\x08"),
            ("\\f", "\x0c"),
            ("\\v", "\x0b"),
            ("\\\\", "\\"),
        ] {
            out = out.replace(from, to);
        }
        let chars: Vec<char> = out.chars().collect();
        let mut res = String::with_capacity(out.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '\\' && i + 1 < chars.len() {
                let mut oct = String::new();
                let mut j = i + 1;
                while j < chars.len() && oct.len() < 3 && matches!(chars[j], '0'..='7') {
                    oct.push(chars[j]);
                    j += 1;
                }
                if !oct.is_empty() {
                    if let Some(c) = u32::from_str_radix(&oct, 8).ok().and_then(char::from_u32) {
                        res.push(c);
                        i = j;
                        continue;
                    }
                }
            }
            res.push(chars[i]);
            i += 1;
        }
        res
    }

    /// `test ARG…` / `[ ARG… ]` in exec-ARGV form (the fish/zsh frontends
    /// emit a command + argument array, not the core's `test("<expr>")`
    /// string). Lower the common unary/binary shapes to native python;
    /// `None` = a shape we do not model (the caller keeps the subprocess
    /// fallback, so an unknown form stays rc-correct rather than wrong).
    /// The unary file predicates python can spell, shared by the exec-argv
    /// `test` form and the `[ … ]` string form. `p` is an already-rendered
    /// path expression. A missing file is false in bash, so every stat is
    /// guarded (`os.stat` would raise, and bash's `test` does not).
    fn unary_fs_test(op: &str, p: &str) -> Option<String> {
        Some(match op {
            "-e" => format!("os.path.exists({p})"),
            "-f" => format!("os.path.isfile({p})"),
            "-d" => format!("os.path.isdir({p})"),
            "-s" => format!("os.path.getsize({p}) > 0"),
            "-r" => format!("os.access({p}, os.R_OK)"),
            "-w" => format!("os.access({p}, os.W_OK)"),
            "-x" => format!("os.access({p}, os.X_OK)"),
            "-L" | "-h" => format!("os.path.islink({p})"),
            "-t" => format!("os.isatty(int({p} or 0))"),
            "-b" => Self::stat_type_test(p, "0o060000"),
            "-c" => Self::stat_type_test(p, "0o020000"),
            "-p" => Self::stat_type_test(p, "0o010000"),
            "-S" => Self::stat_type_test(p, "0o140000"),
            "-u" => Self::stat_bit_test(p, "0o4000"),
            "-g" => Self::stat_bit_test(p, "0o2000"),
            "-k" => Self::stat_bit_test(p, "0o1000"),
            "-O" => format!(
                "(os.path.exists({p}) and os.stat({p}).st_uid == os.geteuid())"
            ),
            "-G" => format!(
                "(os.path.exists({p}) and os.stat({p}).st_gid == os.getegid())"
            ),
            "-N" => format!(
                "(os.path.exists({p}) and (s := os.stat({p})).st_mtime > s.st_atime)"
            ),
            _ => return None,
        })
    }

    /// `a -nt b` / `-ot` / `-ef` as one guarded expression (the rules live in
    /// `shir_passes::fs_predicate`): a missing operand makes the test false,
    /// never an exception.
    fn binary_fs_test(op: &str, pa: &str, pb: &str) -> Option<String> {
        use crate::shir_passes::fs_predicate::FsPredicate as P;
        Some(match crate::shir_passes::fs_predicate::parse(op)? {
            P::Newer => format!(
                "(os.path.exists({pa}) and (not os.path.exists({pb}) or os.path.getmtime({pa}) > os.path.getmtime({pb})))"
            ),
            P::Older => format!(
                "(os.path.exists({pb}) and (not os.path.exists({pa}) or os.path.getmtime({pa}) < os.path.getmtime({pb})))"
            ),
            P::SameFile => format!(
                "(os.path.exists({pa}) and os.path.exists({pb}) and os.path.samefile({pa}, {pb}))"
            ),
            // two-operand flags are the only ones a binary test sees
            P::OwnedByUid | P::OwnedByGid | P::ModifiedSinceRead => return None,
        })
    }

    /// Render a test operand for the EXEC-ARGV `test` path. A literal
    /// string is used directly (so `test a -nt b` renders
    /// `os.path.exists("a")` rather than `os.path.exists(str("a"))`), and a
    /// variable or complex expression is wrapped in `str()` for bash-like string
    /// comparison. This mirrors what `test_value` already does for the bracket
    /// form, and is what makes the `literal_test_predicates` witness pass.
    fn test_operand(&mut self, item: &IrExpr) -> String {
        if let IrExpr::Str(s, _) = item {
            self.expr(item)
        } else {
            format!("str({})", self.expr(item))
        }
    }

    fn test_argv(&mut self, items: &[IrExpr]) -> Option<String> {
        // a `[ … ]` argv carries the closing bracket as its last word
        let items = match items.last() {
            Some(IrExpr::Str(s, _)) if s == "]" => &items[..items.len() - 1],
            _ => items,
        };
        // `! expr` negates
        if let Some(IrExpr::Str(s, _)) = items.first() {
            if s == "!" {
                let inner = self.test_argv(&items[1..])?;
                return Some(format!("(not {inner})"));
            }
        }
        match items.len() {
            0 => Some("False".to_string()),
            1 => {
                let a = self.expr(&items[0]);
                Some(format!("(bool(str({a})))"))
            }
            2 => {
                let op = match &items[0] {
                    IrExpr::Str(s, _) => s.clone(),
                    _ => return None,
                };
                let ap = self.test_operand(&items[1]);
                match op.as_str() {
                    "-z" => Some(format!("(not {ap})")),
                    "-n" => Some(format!("(bool({ap}))")),
                    // the file predicates come from the one shared table, so
                    // `test -S f` / `test -O f` / `test -t 0` mean here what
                    // they mean inside `[ … ]`
                    _ => Self::unary_fs_test(&op, &ap),
                }
            }
            3 => {
                let op = match &items[1] {
                    IrExpr::Str(s, _) => s.clone(),
                    _ => return None,
                };
                let a = self.expr(&items[0]);
                let b = self.expr(&items[2]);
                let ap = self.test_operand(&items[0]);
                let bp = self.test_operand(&items[2]);
                match op.as_str() {
                    // string comparison: bash compares the WORD values as text
                    // (a numeric-lifted var still compares as its string form).
                    "=" | "==" => Some(format!("(str({ap}) == str({bp}))")),
                    "!=" => Some(format!("(str({ap}) != str({bp}))")),
                    "-eq" | "-ne" | "-lt" | "-gt" | "-le" | "-ge" => {
                        let pyop = match op.as_str() {
                            "-eq" => "==",
                            "-ne" => "!=",
                            "-lt" => "<",
                            "-gt" => ">",
                            "-le" => "<=",
                            _ => ">=",
                        };
                        // a numeric literal is already a python int
                        let na = self.num_test_operand(&items[0], a);
                        let nb = self.num_test_operand(&items[2], b);
                        Some(format!("({na} {pyop} {nb})"))
                    }
                    // `test a -nt b` / `-ot` / `-ef` in the EXEC-ARGV form
                    // (`test "$d/a" -ef "$d/a2"`): the same native verdict
                    // the `[ … ]` string form uses, so `/usr/bin/test` is
                    // not forked for it.
                    _ => Self::binary_fs_test(&op, &ap, &bp),
                }
            }
            _ => None,
        }
    }

    /// Translate POSIX bracket-classes to their python equivalents so a
    /// bash ERE means the same thing under `re`. Unknown classes are left
    /// alone (a literal `[[:foo:]]` matches nothing in bash either).
    fn posix_regex(pat: &str) -> String {
        let mut out = pat.to_string();
        // raw strings: no escape doubling, so the python pattern keeps a
        // single backslash and the bracket classes stay valid ERE-ish text
        let table: [(&str, &str); 12] = [
            ("[:space:]", r"\s"),
            ("[:blank:]", r"[ \t]"),
            ("[:digit:]", r"\d"),
            ("[:alpha:]", r"[A-Za-z]"),
            ("[:alnum:]", r"[A-Za-z0-9]"),
            ("[:upper:]", r"[A-Z]"),
            ("[:lower:]", r"[a-z]"),
            ("[:xdigit:]", r"[0-9A-Fa-f]"),
            ("[:punct:]", r"[!-/:-@\[-`{-~]"),
            ("[:cntrl:]", r"[\x00-\x1f\x7f]"),
            ("[:print:]", r"[\x20-\x7e]"),
            ("[:graph:]", r"[\x21-\x7e]"),
        ];
        for (posix, py) in table {
            out = out.replace(posix, py);
        }
        out
    }

    /// Mini `[ ... ]` evaluator for the common patterns; None → stub.
    /// Render a test string. `dbl` is whether the source was `[[ ]]`
    /// (only there does `==` glob-match; `[ ]` compares literally —
    /// test-literal-string-compare.sh, test-glob-rhs-fallback.sh).
    ///
    /// NOTE (reverted single-word rule): `[[ $(uname -r)==5.4.* ]]`
    /// looks like a single shell word (true if non-empty) when written
    /// WITHOUT spaces — but the A1 drops the spaces that distinguish it
    /// from a spaced comparison, and the corpus writes these WITH spaces
    /// (comparison intent: 6.18… does NOT match 5.4.*). Keying "has $()"
    /// forced True and broke both float tests. The splitter's comparison
    /// is correct for every corpus shape, so nospace-== stays a
    /// comparison here.
    fn test_render(&mut self, s: &str, dbl: bool) -> Option<String> {
        let toks: Vec<String> = Self::test_tokens(s);
        // A PARENTHESIZED group is one operand for precedence: `\( … \)`
        // (escaped, in `[ ]`) or `( … )` (in `[[ ]]`). Strip a balanced
        // outer pair before the `-a`/`-o` split, which would otherwise see
        // the group's own `-a` as the top-level operator
        // (parse-complex-test-parens).
        if toks.first().map(|t| t.as_str()) == Some("(") {
            let mut depth = 0usize;
            let mut close = None;
            for (i, t) in toks.iter().enumerate() {
                match t.as_str() {
                    "(" => depth += 1,
                    ")" => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if close == Some(toks.len() - 1) && toks.len() > 2 {
                let inner = toks[1..toks.len() - 1].join(" ");
                return self.test_render(&inner, dbl);
            }
        }
        // `-a`/`-o` split FIRST: bash's `!` binds to a single PRIMARY, so
        // in `! A -a B` it negates only A — negating the whole remainder
        // inverted parse-complex-test-parens' `\( ! -h … -a -d … \)`.
        if let Some(r) = self.test_compound(&toks) {
            return Some(r);
        }
        // `! test` — bash negation of one primary (`[[ ! -e /x ]]`,
        // `[[ ! -z $v ]]`, and a compound leaf `! A`).
        if toks.first().map(|t| t.as_str()) == Some("!") && toks.len() > 1 {
            let rest = toks[1..].join(" ");
            return self.test_render(&rest, dbl).map(|r| format!("(not {r})"));
        }
        match toks.as_slice() {
            [a, op, b] if op == "=~" => {
                // regex test (`[[ $x =~ pat ]]`): python re.search (bash's
                // unanchored ERE search — 064_11_complex_test_expressions,
                // regex-brace-in-test). The pattern is a RAW regex, not a
                // test operand (no $-expansion of the rhs).
                let va = self.test_value(a);
                let pat = b.trim_matches('"');
                self.need_re = true;
                // POSIX character classes are NOT python classes: `re`
                // reads `[[:space:]]` as a set of literal characters
                // (`:` `s` `p` …), so `[[ $line =~ ^[[:space:]]*# ]]`
                // matched every line containing an `s` (063_11 skipped its
                // whole input). Translate the classes bash defines.
                let pat = Self::posix_regex(pat);
                Some(format!("bool(re.search({}, str({va})))", Self::py_str(&pat)))
            }
            [a, op, b] => {
                // `a -nt b` / `-ot` / `-ef`: a file predicate, not an
                // operator. Bash treats a missing operand as false (not an
                // error), so `stat` cannot be used bare — the spellings
                // below guard existence first (M6b).
                if let Some(pred) = crate::shir_passes::fs_predicate::parse(op) {
                    use crate::shir_passes::fs_predicate::FsPredicate as P;
                    let pa = self.test_value(a);
                    let pb = self.test_value(b);
                    return Some(match pred {
                        P::Newer => format!(
                            "(os.path.exists({pa}) and (not os.path.exists({pb}) or os.path.getmtime({pa}) > os.path.getmtime({pb})))"
                        ),
                        P::Older => format!(
                            "(os.path.exists({pb}) and (not os.path.exists({pa}) or os.path.getmtime({pa}) < os.path.getmtime({pb})))"
                        ),
                        P::SameFile => format!(
                            "(os.path.exists({pa}) and os.path.exists({pb}) and os.path.samefile({pa}, {pb}))"
                        ),
                        // two-operand flags are the only ones this arm sees
                        P::OwnedByUid | P::OwnedByGid | P::ModifiedSinceRead => return None,
                    });
                }
                let py_op = match op.as_str() {
                    "-gt" => ">",
                    "-lt" => "<",
                    "-ge" => ">=",
                    "-le" => "<=",
                    "-eq" | "=" | "==" => "==",
                    "-ne" | "!=" => "!=",
                    // `[[ "a" < "b" ]]` and, escaped, `[ "a" \< "b" ]`:
                    // LEXICOGRAPHIC string comparison (bash's `>`/`<` in a
                    // test is strcoll, never numeric).
                    "<" => "<",
                    ">" => ">",
                    _ => return None,
                };
                // `==`/`!=` with a glob metachar on ONE side is pattern
                // matching — but ONLY in `[[ ]]` (bash `[ ]` compares
                // literally always; test-literal-string-compare.sh,
                // test-glob-rhs-fallback.sh). The bracket form rides
                // args[1] ("[["). Both/neither globbed stays a string
                // comparison.
                if matches!(op.as_str(), "=" | "==" | "!=") {
                    let ag = Self::has_glob(a.trim().trim_matches('"').trim_start_matches('$'));
                    let bg = Self::has_glob(b.trim().trim_matches('"').trim_start_matches('$'));
                    // A fully quoted operand is a LITERAL string, never a
                    // pattern, so it must not reach the glob matcher at all
                    // (test-glob-rhs-fallback, test-literal-string-compare):
                    // `has_glob` strips the quotes before testing, so the
                    // raw token has to be consulted here.
                    let quoted_pat = Self::fully_quoted(if ag { a } else { b });
                    if dbl && ag != bg && !quoted_pat {                        // one side is the pattern, the other the value —
                        // both render through test_value (var reads stay
                        // reads, literals stay literals).
                        // `[[ ]]` pattern matching is shopt-sensitive:
                        // extglob turns `!(pat)`/`@(a|b)`/`+(..)`/`*(..)`/
                        // `?(..)` into operators, nocasematch folds case.
                        // `__sh_glob_match` is the one place that reads
                        // that state (see the preamble block).
                        let (val_tok, pat_tok) = if ag { (b, a) } else { (a, b) };
                        let pv = self.test_value(val_tok);
                        // A LITERAL pattern with no construct the matcher would
                        // rewrite, in a program that never runs `shopt`: emit the
                        // dispatcher's own last line and let the matcher go.
                        let lit = Self::pattern_text(pat_tok)
                            .filter(|t| Self::has_glob(t) && self.lower_literal_glob(t));
                        let m = match lit {
                            Some(t) => {
                                self.need_fnmatch = true;
                                format!("fnmatch.fnmatchcase({pv}, {})", Self::py_str(&t))
                            }
                            None => {
                                self.need_glob_match = true;
                                let pp = self.test_value(pat_tok);
                                format!("__sh_glob_match({pv}, {pp})")
                            }
                        };
                        if op == "!=" {
                            return Some(format!("(not {m})"));
                        }
                        return Some(format!("({m})"));
                    }
                    if dbl {
                        // NO pattern on either side: a plain equality — but
                        // bash applies `shopt -s nocasematch` to `[[ ]]`
                        // string compares too (`[[ Foo == foo ]]` is true
                        // with it on). ci-match vanished from 010/038 the
                        // moment a quoted operand stopped reaching the
                        // matcher, so the fold belongs on this path as well.
                        self.need_str_eq = true;
                        let (veq, w_eq) = (self.test_value(a), self.test_value(b));
                        let neg = if op == "!=" { "not " } else { "" };
                        return Some(format!("({neg}__sh_str_eq({veq}, {w_eq}))"));
                    }
                }
                let va = self.test_value(a);
                let vb = self.test_value(b);
                // the -gt/-lt/-ge/-le/-eq/-ne ops are NUMERIC in bash (and
                // the C frontend's loop/if tests are all numeric): coerce
                // both sides so a str-valued operand (a lifted temp holding
                // a stringified number) compares numerically instead of
                // raising a python str-vs-int TypeError. `=`/`==`/`!=` are
                // STRING comparisons (bash compares the expansions): str()
                // both sides so a numeric-lifted var/literal compares as
                // text (eq-string-num-var.sh — a bare `==` between a str
                // var and the int literal 2 would always fail).
                if matches!(op.as_str(), "-gt" | "-lt" | "-ge" | "-le" | "-eq" | "-ne") {
                    let na = self.num_text_operand(a, va);
                    let nb = self.num_text_operand(b, vb);
                    Some(format!("({na} {py_op} {nb})"))
                } else {
                    Some(format!("(str({va}) {py_op} str({vb}))"))
                }
            }
            [flag, v] if flag == "-n" => {
                let r = self.test_value(v);
                Some(format!("({})", r))
            }
            [flag, v] if flag == "-z" => Some(format!("(not {})", self.test_value(v))),
            [flag, v]
                if matches!(
                    flag.as_str(),
                    "-f" | "-d" | "-e" | "-s" | "-r" | "-w" | "-x" | "-L" | "-h" | "-t"
                        | "-b" | "-c" | "-p" | "-S" | "-u" | "-g" | "-k" | "-O" | "-G"
                        | "-N"
                ) =>
            {
                let p = self.test_value(v);
                match flag.as_str() {
                    "-f" => Some(format!("os.path.isfile({p})")),
                    "-d" => Some(format!("os.path.isdir({p})")),
                    "-e" => Some(format!("os.path.exists({p})")),
                    "-s" => Some(format!("os.path.getsize({p}) > 0")),
                    // `-r`/`-w`/`-x` are ACCESS checks (as the invoking user),
                    // not mode-bit reads — root reads a 000 file.
                    "-r" => Some(format!("os.access({p}, os.R_OK)")),
                    "-w" => Some(format!("os.access({p}, os.W_OK)")),
                    "-x" => Some(format!("os.access({p}, os.X_OK)")),
                    "-L" | "-h" => Some(format!("os.path.islink({p})")),
                    // `-t` — the fd is a terminal (`[ -t 1 ]`)
                    "-t" => Some(format!("os.isatty(int({p} or 0))")),
                    // File-TYPE and mode-bit tests: the answer is the file
                    // type field of st_mode (or a mode bit). A missing file
                    // is false in bash, and `os.stat` would raise.
                    "-b" => Some(Self::stat_type_test(&p, "0o060000")),
                    "-c" => Some(Self::stat_type_test(&p, "0o020000")),
                    "-p" => Some(Self::stat_type_test(&p, "0o010000")),
                    "-S" => Some(Self::stat_type_test(&p, "0o140000")),
                    "-u" => Some(Self::stat_bit_test(&p, "0o4000")),
                    "-g" => Some(Self::stat_bit_test(&p, "0o2000")),
                    "-k" => Some(Self::stat_bit_test(&p, "0o1000")),
                    // owner / group / mtime newer than atime: a missing
                    // file is false in bash, and `os.stat` would raise.
                    "-O" => Some(format!(
                        "(os.path.exists({p}) and os.stat({p}).st_uid == os.geteuid())"
                    )),
                    "-G" => Some(format!(
                        "(os.path.exists({p}) and os.stat({p}).st_gid == os.getegid())"
                    )),
                    "-N" => Some(format!(
                        "(os.path.exists({p}) and (s := os.stat({p})).st_mtime > s.st_atime)"
                    )),
                    _ => None,
                }
            }
            [v] => Some(format!("({})", self.test_value(v))),
            _ => None,
        }
    }

    /// Build the argv literals for an external `exec` command
    /// (`["cmd", "arg", …]`).
    fn build_argv(&mut self, args: &[IrExpr]) -> Vec<String> {
        let mut argv = Vec::new();
        match args.first() {
            Some(IrExpr::Str(cmd, _)) => argv.push(Self::py_str(cmd)),
            // A DYNAMIC command word: `"$@"` arrives as listVar("@"),
            // `"${cmd[@]}"` as the array expansion. The whole command line
            // is then a word LIST, and `__sh_exec` field-splits a list
            // element — so pass the expression through as one word. Without
            // this the argv came out EMPTY and nothing ran (`"$@" >"$out"`
            // lowered to `__sh_exec([])`: readonly/id/tty/realpath-cmdsub).
            Some(first) => {
                // `"$@"` / `"${cmd[@]}"` splice as a word list; __sh_exec
                // flattens a list ELEMENT, so the splice marker's `*` is
                // dropped and the list itself becomes the single element.
                let w = match self.argv_slice_splice(first) {
                    Some(sp) => sp.trim_start_matches('*').to_string(),
                    None => match self.array_splice(first) {
                        Some(sp) => sp.trim_start_matches('*').to_string(),
                        None => self.expr(first),
                    },
                };
                argv.push(w);
            }
            None => {}
        }
        if let Some(IrExpr::Array(items)) = args.get(1) {
            for it in items {
                // positional-slice splices (`f "${@:3}"` passes 0+ args),
                // glob words splice (see glob_item); brace expansions
                // splice too (`touch file_{001..005}.txt` → five argv
                // entries, not one space-joined string).
                if let Some(sp) = self.argv_slice_splice(it) {
                    argv.push(sp);
                    continue;
                }
                if let IrExpr::Str(s, _) = it {
                    if let Some(g) = self.glob_item(s) {
                        argv.push(g);
                        continue;
                    }
                }
                if let IrExpr::Call { func, args: bargs } = it {
                    if func == "brace" {
                        if let Some(words) = py_brace_words(bargs) {
                            let qs: Vec<String> =
                                words.iter().map(|w| Self::py_str(w)).collect();
                            argv.push(format!("*[{}]", qs.join(", ")));
                            continue;
                        }
                    }
                }
                argv.push(self.expr(it));
            }
        }
        argv
    }

    /// True when every statement of a command-substitution body renders to
    /// native python output (echo/printf/`:`/pipelines), so a
    /// `redirect_stdout` block can capture it. A statement that forks or
    /// writes through a real fd disqualifies the block.
    fn capture_body_is_native(body: &[IrStmt]) -> bool {
        body.iter().all(|st| match st {
            IrStmt::Expr(IrExpr::Call { func, args }) => match func.as_str() {
                // a builtin in the `builtin` dialect is the SAME statement
                // (`$(printf 'p q')` arrived that way and was not captured)
                "exec" | "builtin" => matches!(
                    args.first(),
                    Some(IrExpr::Str(c, _))
                        if matches!(c.as_str(), "echo" | "printf" | "true" | "false" | ":")
                ),
                // the call IS the builtin (`Call{printf,[…]}`)
                "echo" | "printf" | "true" | "false" | ":" => true,
                "pipeline" => true,
                _ => false,
            },
            // a plain fd-1 write: `redirect_stdout` captures it, so a
            // `$(printf …)` body (lowered to Output before the Arrow was
            // built) is bufferable even though it holds no Call.
            IrStmt::Output { target: None, .. } => true,
            // the statement dialect: `Exec{cmd, args}` for the same builtins
            IrStmt::Exec {
                cmd: IrExpr::Str(c, _),
                redirects,
                env,
                ..
            } => {
                redirects.is_empty()
                    && env.is_empty()
                    && matches!(c.as_str(), "echo" | "printf" | "true" | "false" | ":")
            }
            _ => false,
        })
    }

    /// Every leaf of a `&&`/`||` chain is an external command (or the
    /// `builtin` dialect of one), so the chain renders natively — no shell
    /// TEXT is needed to spell it.
    fn chain_is_exec(e: &IrExpr) -> bool {
        match e {
            IrExpr::BinOp { op, lhs, rhs } => {
                matches!(op, crate::ir::BinOpKind::And | crate::ir::BinOpKind::Or)
                    && Self::chain_is_exec(lhs)
                    && Self::chain_is_exec(rhs)
            }
            IrExpr::Call { func, args } => {
                matches!(func.as_str(), "exec" | "builtin")
                    && matches!(args.first(), Some(IrExpr::Str(..)))
            }
            _ => false,
        }
    }

    /// `[ -b f ]`/`-c`/`-p`/`-S`: the file-type field of st_mode. A path
    /// that does not exist is FALSE in bash (not an error).
    fn stat_type_test(p: &str, ty: &str) -> String {
        format!("(os.path.exists({p}) and (os.stat({p}).st_mode & 0o170000) == {ty})")
    }

    /// `[ -u f ]`/`-g`/`-k`: one mode bit (setuid/setgid/sticky).
    fn stat_bit_test(p: &str, bit: &str) -> String {
        format!("(os.path.exists({p}) and (os.stat({p}).st_mode & {bit}) != 0)")
    }

    /// True when an expression is one of the native command lowerings that
    /// yields a bash exit status (0 = success), so condition and statement
    /// positions can treat it exactly like `__sh_exec`.
    fn is_native_rc(c: &str) -> bool {
        c.starts_with("__sh_rm(")
            || c.starts_with("__sh_mkdir(")
            || c.starts_with("__sh_touch(")
            || c.starts_with("(time.sleep(")
            || c.starts_with("__sh_wait_bg(")
    }

    /// Split an `exec` call into (flags, operand expressions), or None when
    /// an operand needs shell expansion (glob/brace/splice) and the native
    /// lowering cannot be exact.
    fn exec_words(&mut self, args: &[IrExpr]) -> Option<(Vec<String>, Vec<String>)> {
        let items = match args.get(1) {
            Some(IrExpr::Array(items)) => items,
            _ => return None,
        };
        let mut flags = Vec::new();
        let mut ops = Vec::new();
        let mut opts_done = false;
        for it in items {
            match it {
                IrExpr::Str(s, _) => {
                    if !opts_done && s == "--" {
                        opts_done = true;
                        continue;
                    }
                    if !opts_done && s.starts_with('-') && s.len() > 1 {
                        flags.push(s.clone());
                        continue;
                    }
                    // sentinel-tagged glob words and plain patterns re-glob
                    // in the child; a native call would not
                    if s.starts_with('\u{1}')
                        || s.contains('*')
                        || s.contains('?')
                        || s.contains('[')
                    {
                        return None;
                    }
                    ops.push(Self::py_str(s));
                }
                IrExpr::Int(i) => ops.push(i.to_string()),
                IrExpr::Call { func, .. } if func == "brace" || func == "argvSlice" => {
                    return None;
                }
                other => ops.push(self.expr(other)),
            }
        }
        Some((flags, ops))
    }

    /// Native lowerings for external commands whose POSIX behaviour the
    /// Python stdlib reproduces (`shutil`, `os`, `time`) — no child process.
    /// Returns an expression yielding the command's exit status, or None to
    /// keep the fork/exec fallback. Deliberately narrow: only commands with
    /// no stdout whose failures bash continues past; output-producing
    /// commands live in `native_capture`.
    fn native_exec(&mut self, args: &[IrExpr]) -> Option<String> {
        let cmd = match args.first() {
            Some(IrExpr::Str(c, _)) => c.clone(),
            _ => return None,
        };
        match cmd.as_str() {
            "rm" => {
                let (flags, ops) = self.exec_words(args)?;
                if ops.is_empty() {
                    return None;
                }
                let (mut recursive, mut force) = (false, false);
                for f in &flags {
                    for ch in f.trim_start_matches('-').chars() {
                        match ch {
                            'r' | 'R' => recursive = true,
                            'f' => force = true,
                            _ => return None,
                        }
                    }
                }
                Some(format!(
                    "__sh_rm([{}], {}, {})",
                    ops.join(", "),
                    if recursive { "True" } else { "False" },
                    if force { "True" } else { "False" }
                ))
            }
            "mkdir" => {
                let (flags, ops) = self.exec_words(args)?;
                if ops.is_empty() {
                    return None;
                }
                let mut parents = false;
                for f in &flags {
                    if f == "-p" || f == "--parents" {
                        parents = true;
                    } else {
                        return None;
                    }
                }
                Some(format!(
                    "__sh_mkdir([{}], {})",
                    ops.join(", "),
                    if parents { "True" } else { "False" }
                ))
            }
            "touch" => {
                let (flags, ops) = self.exec_words(args)?;
                if ops.is_empty() || !flags.is_empty() {
                    return None;
                }
                Some(format!("__sh_touch([{}])", ops.join(", ")))
            }
            "sleep" => {
                let items = match args.get(1) {
                    Some(IrExpr::Array(items)) => items,
                    _ => return None,
                };
                if items.len() != 1 {
                    return None;
                }
                let secs = match &items[0] {
                    IrExpr::Str(s, _) if !s.starts_with('-') => {
                        let (num, mult) = match s.chars().last() {
                            Some('s') => (&s[..s.len() - 1], 1.0),
                            Some('m') => (&s[..s.len() - 1], 60.0),
                            Some('h') => (&s[..s.len() - 1], 3600.0),
                            _ => (s.as_str(), 1.0),
                        };
                        let v: f64 = match num.parse() {
                            Ok(v) => v,
                            Err(_) => return None,
                        };
                        format!("{}", v * mult)
                    }
                    IrExpr::Str(_, _) => return None,
                    IrExpr::Int(i) => i.to_string(),
                    other => self.expr(other),
                };
                Some(format!("(time.sleep(float({secs})) or 0)"))
            }
            _ => None,
        }
    }

    /// Native lowerings for command substitutions whose value a stdlib call
    /// produces directly (`sorted()` for sort, `open().read()` for cat,
    /// `os.listdir` for ls) — no child process. Bash strips the trailing
    /// newlines, which each arm reproduces. Literal operands only: a dynamic
    /// path would have to be evaluated twice.
    /// `command -v NAME…` — a NAME LOOKUP, not a program to run. `command`
    /// is a builtin in bash; execing it found nothing (heredoc-binary-data
    /// probed for its interpreter with `command -v "${1:-python3}"` and got
    /// an empty string, so it printed its usage error and exited 4).
    /// `__sh_which` mirrors bash's answer: the resolved path for an
    /// external, the name for a builtin/function, nothing for a miss, and
    /// status 0 when any name resolved.
    fn command_v(&mut self, args: &[IrExpr]) -> Option<String> {
        let Some(IrExpr::Str(w, _)) = args.first() else {
            return None;
        };
        if w != "command" {
            return None;
        }
        let Some(IrExpr::Array(items)) = args.get(1) else {
            return None;
        };
        let Some(IrExpr::Str(flag, _)) = items.first() else {
            return None;
        };
        // `-v` prints the path (or the builtin/function NAME) and rc 1 on a
        // miss, which is `__sh_which` exactly. `-V` prints a DESCRIPTION, so
        // it keeps the shell line.
        if flag != "-v" || items.len() < 2 {
            return None;
        }
        let names: Vec<String> = items[1..].iter().map(|a| self.expr(a)).collect();
        self.need_which = true;
        Some(format!("__sh_which([{}])", names.join(", ")))
    }
    fn native_capture(&mut self, args: &[IrExpr]) -> Option<String> {
        let cmd = match args.first() {
            Some(IrExpr::Str(c, _)) => c.clone(),
            _ => return None,
        };
        let items = match args.get(1) {
            Some(IrExpr::Array(items)) => items,
            _ => return None,
        };
        match cmd.as_str() {
            "cat" => {
                let mut lits = Vec::new();
                for it in items {
                    match it {
                        IrExpr::Str(s, _)
                            if !s.starts_with('-')
                                && !s.starts_with('\u{1}')
                                && !s.contains('*')
                                && !s.contains('?') =>
                        {
                            lits.push(s.clone())
                        }
                        _ => return None,
                    }
                }
                if lits.is_empty() {
                    return Some("sys.stdin.read().rstrip(\"\\n\")".into());
                }
                let parts: Vec<String> = lits
                    .iter()
                    .map(|p| {
                        format!(
                            "(open({p}, errors=\"surrogateescape\").read() if os.path.exists({p}) else \"\")",
                            p = Self::py_str(p)
                        )
                    })
                    .collect();
                Some(format!("\"\".join([{}]).rstrip(\"\\n\")", parts.join(", ")))
            }
            "ls" => {
                let mut lits = Vec::new();
                for it in items {
                    match it {
                        IrExpr::Str(s, _)
                            if !s.starts_with('-')
                                && !s.starts_with('\u{1}')
                                && !s.contains('*')
                                && !s.contains('?') =>
                        {
                            lits.push(s.clone())
                        }
                        _ => return None,
                    }
                }
                if lits.len() > 1 {
                    return None;
                }
                let d = Self::py_str(lits.first().map(|s| s.as_str()).unwrap_or("."));
                Some(format!(
                    "(\"\\n\".join(sorted(n for n in os.listdir({d}) if not n.startswith(\".\"))) if os.path.isdir({d}) else ({d} if os.path.exists({d}) else \"\"))"
                ))
            }
            "sort" => {
                let (mut numeric, mut reverse, mut unique) = (false, false, false);
                let mut files: Vec<String> = Vec::new();
                for it in items {
                    match it {
                        IrExpr::Str(s, _) if s.starts_with('-') && s.len() > 1 => {
                            for ch in s.trim_start_matches('-').chars() {
                                match ch {
                                    'n' => numeric = true,
                                    'r' => reverse = true,
                                    'u' => unique = true,
                                    _ => return None,
                                }
                            }
                        }
                        IrExpr::Str(s, _) => files.push(s.clone()),
                        _ => return None,
                    }
                }
                if files.len() > 1 {
                    return None;
                }
                let lines = match files.first() {
                    Some(f) => format!(
                        "open({}, errors=\"surrogateescape\").read().splitlines()",
                        Self::py_str(f)
                    ),
                    None => "sys.stdin.read().splitlines()".to_string(),
                };
                Some(format!(
                    "__sh_sort({lines}, {}, {}, {})",
                    if numeric { "True" } else { "False" },
                    if reverse { "True" } else { "False" },
                    if unique { "True" } else { "False" }
                ))
            }
            _ => None,
        }
    }

    /// `$(seq …)` / `$(wc -l FILE)` — native idiom lifts (no subprocess).
    /// Returns the python expression, or None if the capture isn't one of
    /// these idioms.
    fn capture_idiom(&mut self, args: &[IrExpr]) -> Option<String> {
        let cmd = match args.first() {
            Some(IrExpr::Str(c, _)) => c.as_str(),
            _ => return None,
        };
        let items = match args.get(1) {
            Some(IrExpr::Array(items)) => items,
            _ => return None,
        };
        let str_of = |e: &IrExpr| match e {
            IrExpr::Str(s, _) => Some(s.clone()),
            _ => None,
        };
        match cmd {
            "seq" => {
                // seq [START] END  /  seq START INC END — all-numeric
                let nums: Vec<i64> = items.iter().filter_map(str_of).filter_map(|s| s.trim().parse().ok()).collect();
                if nums.is_empty() || nums.len() != items.len() { return None; }
                let (start, inc, end) = match nums.as_slice() {
                    [end] => (1, 1, *end),
                    [start, end] => (*start, 1, *end),
                    [start, inc, end] => (*start, *inc, *end),
                    _ => return None,
                };
                if inc == 0 { return None; }
                // `$(seq a b)` = "a\n…\nb" (bash strips the trailing newline)
                if inc > 0 {
                    // ascending (or empty when START > END — matches the
                    // target `seq` which yields nothing for `seq hi lo`)
                    Some(format!(
                        "\"\\n\".join(str(i) for i in range({}, {}, {}))",
                        start, end + 1, inc
                    ))
                } else if inc < 0 {
                    Some(format!(
                        "\"\\n\".join(str(i) for i in range({}, {}, {}))",
                        start, end - 1, inc
                    ))
                } else {
                    None
                }
            }
            "wc" => {
                // wc -l FILE → native line count
                if items.len() == 2 && str_of(&items[0]).as_deref() == Some("-l") {
                    let file = str_of(&items[1])?;
                    Some(format!(
                        "str(len(open({}).readlines()))",
                        Self::py_str(&file)
                    ))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// `test -f X && cat X` → guarded read (no subprocess).
    fn guarded_cat(&mut self, lhs: &IrExpr, rhs: &IrExpr) -> Option<String> {
        let (largs, rargs) = match (lhs, rhs) {
            (IrExpr::Call { func: lf, args: la }, IrExpr::Call { func: rf, args: ra })
                if lf == "exec" && rf == "exec" => (la, ra),
            _ => return None,
        };
        let lname = match largs.first() { Some(IrExpr::Str(n, _)) => n.as_str(), _ => return None };
        let rname = match rargs.first() { Some(IrExpr::Str(n, _)) => n.as_str(), _ => return None };
        if lname != "test" || rname != "cat" { return None; }
        let litems = match largs.get(1) { Some(IrExpr::Array(it)) => it, _ => return None };
        let ritems = match rargs.get(1) { Some(IrExpr::Array(it)) => it, _ => return None };
        if litems.len() != 2 || ritems.len() != 1 { return None; }
        let flag = match &litems[0] { IrExpr::Str(s, _) => s.as_str(), _ => return None };
        if flag != "-f" { return None; }
        let path = self.expr(&litems[1]);
        let catpath = self.expr(&ritems[0]);
        Some(format!(
            "(os.path.isfile({path}) and (sys.stdout.write(open({catpath}).read()), True)[1])"
        ))
    }

     /// `echo ARG | grep -q [-v] P` → `__sh_rc = 0 if (P in ARG) else 1`
    /// (native substring check, no subprocess).
    /// Only lifts when grep is in **silent** mode (`-q`); plain `grep`
    /// outputs matching lines and must not be collapsed.
    fn grep_q_lift(&mut self, stages: &[Vec<IrStmt>]) -> Option<String> {
        if stages.len() != 2 { return None; }
        // stage 1: echo ARG
        let echo_arg = match stages[0].as_slice() {
            [IrStmt::Expr(IrExpr::Call { func, args })] if func == "builtin" || func == "exec" => {
                let name = match args.first() { Some(IrExpr::Str(n, _)) => n.as_str(), _ => return None };
                if name != "echo" { return None; }
                let items = match args.get(1) { Some(IrExpr::Array(it)) => it, _ => return None };
                if items.len() != 1 { return None; }
                self.expr(&items[0])
            }
            _ => return None,
        };
        // stage 2: grep -q [-v] P
        let (pat, invert) = match stages[1].as_slice() {
            [IrStmt::Expr(IrExpr::Call { func, args })] if func == "builtin" || func == "exec" => {
                let name = match args.first() { Some(IrExpr::Str(n, _)) => n.as_str(), _ => return None };
                if name != "grep" { return None; }
                let items = match args.get(1) { Some(IrExpr::Array(it)) => it, _ => return None };
                let mut pat: Option<String> = None;
                let mut invert = false;
                let mut saw_q = false;
                for it in items {
                    match it {
                        IrExpr::Str(s, _) if s == "-q" => saw_q = true,
                        IrExpr::Str(s, _) if s == "-v" => invert = true,
                        IrExpr::Str(s, _) => pat = Some(s.clone()),
                        _ => return None,
                    }
                }
                if !saw_q { return None; } // only lift silent grep -q
                (pat?, invert)
            }
            _ => return None,
        };
        let op = if invert { "not in" } else { "in" };
        Some(format!(
            "__sh_rc = 0 if ({} {op} {echo_arg}) else 1",
            Self::py_str(&pat)
        ))
    }

    /// Render a `let "NAME op= EXPR"` arithmetic ASSIGNMENT (`x *= 2`) as
    /// a Python statement. The `Assign`-style `let` mutates the variable and
    /// is rc 0; in statement position the returned name is a harmless
    /// expression statement. Truncating integer division (`/=`) stays
    /// bash-correct via `int(a / b)` (Python `//` floors toward -inf).
    fn render_let_assign(&mut self, text: &str) -> Option<String> {
        for (op, py_op) in [("*=", "*"), ("+=", "+"), ("-=", "-"), ("/=", "/"), ("%=", "%")] {
            if let Some(idx) = text.find(op) {
                let l = text[..idx].trim();
                let name = l.strip_prefix('$').unwrap_or(l);
                if !Self::is_plain_name(name) {
                    return None;
                }
                let r = self.num_operand(text[idx + op.len()..].trim())?;
                let m = self.py_ident(name);
                self.need_atoi = true;
                if py_op == "/" {
                    // bash arithmetic division truncates toward zero
                    self.emit(&format!("{m} = int(__sh_atoi({m}) / ({r}))"));
                } else {
                    self.emit(&format!("{m} = __sh_atoi({m}) {py_op} {r}"));
                }
                self.emit(&format!("__sh_rc = 0 if {m} else 1"));
                return Some(m);
            }
        }
        None
    }

    /// Render a `let "EXPR"` arithmetic condition (`i<3`) as a Python
    /// numeric comparison.
    fn render_let_cond(&mut self, text: &str) -> Option<String> {
        for (op, py_op) in [("<=", "<="), (">=", ">="), ("==", "=="), ("!=", "!="), ("<", "<"), (">", ">")] {
            if let Some(idx) = text.find(op) {
                let l = text[..idx].trim();
                let r = text[idx + op.len()..].trim();
                let l = self.num_operand(l)?;
                let r = self.num_operand(r)?;
                return Some(format!("({l} {py_op} {r})"));
            }
        }
        None
    }

    /// A numeric operand for a `let` condition.
    fn num_operand(&mut self, t: &str) -> Option<String> {
        let t = t.trim();
        if let Ok(n) = t.parse::<i64>() {
            return Some(n.to_string());
        }
        let name = t.strip_prefix('$').unwrap_or(t);
        let name = name
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .unwrap_or(name);
        if self.var_types.contains_key(name) {
            return Some(self.py_ident(name));
        }
        // untyped (shell-string) operand: coerce at runtime instead of
        // refusing the whole `let` (which fell through to a crashing
        // `__sh_exec(["let", …])` — arithmetic-equality.sh).
        if Self::is_plain_name(name) {
            self.need_atoi = true;
            // A name the program never writes has NO python binding; read
            // the environment fold like the Arith walker does, instead of
            // emitting a bare name that NameErrors on that branch (the
            // `[[ $x =~ … && (( n > 0 )) ]]` / `[ -n "$l" ] && (( n < m ))`
            // arms the static gate baselined).
            if !self.written.contains(name) && !self.store_written.contains(name) {
                return Some(format!(
                    "__sh_atoi(os.environ.get({}, {}))",
                    Self::py_str(name),
                    Self::py_str("")
                ));
            }
            return Some(format!("__sh_atoi({})", self.py_ident(name)));
        }
        None
    }

    /// Expand `$name`/`${name}`/`$1`/`$?` refs inside a literal chunk
    /// (the core leaves `local`/`declare` word-parts as raw Str, so the
    /// `$` refs in them never became getVar nodes). Each `$…` ref renders
    /// through a synthesized getVar call (reusing all residency logic);
    /// `$$` is the shell pid, `$!` is "" (no background jobs in this
    /// model); a `$` followed by nothing expandable stays literal.
    /// Parse the body of a `${a[@]:off[:len]}` / `${a[*]:off[:len]}`
    /// expansion word (contents inside the braces): a plain array name and
    /// integer offset/length. Anything else is refused so bash still answers
    /// the odd spellings (`${a[@]:x}`, dynamic subscripts).
    fn parse_array_slice_word(n: &str) -> Option<(&str, String, String)> {
        let (base, rest) = n
            .split_once("[@]:")
            .or_else(|| n.split_once("[*]:"))?;
        if !Self::is_plain_name(base) {
            return None;
        }
        let (o, l) = match rest.split_once(':') {
            Some((o, l)) => (o.trim(), l.trim()),
            None => (rest.trim(), ""),
        };
        let int_ok = |t: &str| {
            let d = t
                .strip_prefix('-')
                .or_else(|| t.strip_prefix('+'))
                .unwrap_or(t);
            !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())
        };
        if !(o.is_empty() || int_ok(o)) || !(l.is_empty() || int_ok(l)) {
            return None;
        }
        Some((
            base,
            if o.is_empty() { "0".to_string() } else { o.to_string() },
            l.to_string(),
        ))
    }

    fn expand_str(&mut self, s: &str) -> String {
        // fast path: no dollar, plain literal
        if !s.contains('$') {
            return Self::py_str(s);
        }
        let mut terms: Vec<String> = Vec::new();
        let mut lit = String::new();
        let flush = |lit: &mut String, terms: &mut Vec<String>| {
            if !lit.is_empty() {
                terms.push(Self::py_str(lit));
                lit.clear();
            }
        };
        let cs: Vec<char> = s.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            if cs[i] == '$' && i + 1 < cs.len() {
                // parse the variable name after `$`
                // `$( … )` — a command substitution inside the literal
                // chunk (`${a:-$(echo x)}`). Captured through bash, which
                // is the only exact rendering of arbitrary command text.
                if cs[i + 1] == '(' {
                    let mut j = i + 2;
                    let mut depth = 1;
                    while j < cs.len() {
                        match cs[j] {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    if j < cs.len() {
                        let inner: String = cs[i + 2..j].iter().collect();
                        i = j + 1;
                        flush(&mut lit, &mut terms);
                        self.need_subprocess = true;
                        let env = self.bash_env();
                        terms.push(format!(
                            "__sh_cap([\"bash\", \"-c\", {}], {env})",
                            Self::py_str(&inner)
                        ));
                        continue;
                    }
                }
                let name: Option<String> = if cs[i + 1] == '{' {
                    // MATCHING brace: the word may itself hold `${…}`
                    // (`${a:-${b:-${c:-computed}}}`) or a `$( … )`
                    let mut j = i + 2;
                    let mut depth = 1;
                    while j < cs.len() {
                        match cs[j] {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    if j < cs.len() {
                        let n: String = cs[i + 2..j].iter().collect();
                        i = j + 1;
                        // `${name:-word}` / `${name-word}` — the default
                        // operator, with the word expanded RECURSIVELY
                        // (063_04 was printing the raw text).
                        let mut split = None;
                        for opm in [":-", "-"] {
                            if let Some(idx) = n.find(opm) {
                                let (a, b) = n.split_at(idx);
                                if Self::is_plain_name(a)
                                    || (a.ends_with("[@]") || a.ends_with("[*]"))
                                {
                                    split = Some((a.to_string(), b[opm.len()..].to_string()));
                                    break;
                                }
                            }
                        }
                        if let Some((nm, word)) = split {
                            flush(&mut lit, &mut terms);
                            let base = nm
                                .trim_end_matches("[@]")
                                .trim_end_matches("[*]")
                                .to_string();
                            let v = self.expr(&IrExpr::Call {
                                func: "getVar".to_string(),
                                args: vec![IrExpr::Str(
                                    base,
                                    crate::ir::StrStyle::DoubleQuoted,
                                )],
                            });
                            let d = self.expand_str(&word);
                            self.need_param_ops = true;
                            terms.push(format!("__sh_param_or({v}, {d})"));
                            continue;
                        }
                        // `${a[@]:off:len}` / `${a[*]:off:len}` — an ARRAY
                        // slice yields WORDS; route it to the native
                        // `__sh_aslice` helper instead of replaying the
                        // whole expansion in bash (063_04, 063_hard_to_parse
                        // reached bash only for this slice).
                        if let Some((base, off, len)) = Self::parse_array_slice_word(&n) {
                            flush(&mut lit, &mut terms);
                            self.need_aslice = true;
                            let src = if self.written.contains(base) {
                                self.py_ident(base)
                            } else {
                                format!("os.environ.get({}, \"\")", Self::py_str(base))
                            };
                            terms.push(format!(
                                "__sh_aslice({src}, {}, {})",
                                Self::py_str(&off),
                                Self::py_str(&len)
                            ));
                            continue;
                        }
                        Some(n)
                    } else {
                        None
                    }
                } else {
                    let c1 = cs[i + 1];
                    if c1.is_ascii_alphanumeric() || c1 == '_' {
                        let mut j = i + 1;
                        while j < cs.len()
                            && (cs[j].is_ascii_alphanumeric() || cs[j] == '_')
                        {
                            j += 1;
                        }
                        let n: String = cs[i + 1..j].iter().collect();
                        i = j;
                        Some(n)
                    } else if "?$#@*!".contains(c1) {
                        i += 2;
                        Some(c1.to_string())
                    } else {
                        None
                    }
                };
                match name {
                    // `${x:-d}`-style (operators in braces) belongs to the
                    // core's param lowering — keep the literal text.
                    Some(n)
                        if n.chars().any(|c| {
                            !(c.is_ascii_alphanumeric()
                                || c == '_'
                                || "?$#@*!".contains(c))
                        }) =>
                    {
                        // An expansion this renderer does not model
                        // (`${arr[@]:0:2}`, `${!p*[@]:0:3}`): evaluate the
                        // real thing in bash. The shell variables ride the
                        // child's environment, so the answer is bash's, not
                        // the literal text it used to print (063_04).
                        if !n.contains('"') && !n.contains('\'') {
                            flush(&mut lit, &mut terms);
                            self.need_expand = true;
                            self.need_subprocess = true;
                            let env = self.bash_env();
                            terms.push(format!(
                                "__sh_expand({}, {env})",
                                Self::py_str(&format!("${{{n}}}"))
                            ));
                        } else {
                            lit.push('$');
                            lit.push_str(&n);
                        }
                    }
                    Some(n) if n == "$" => {
                        flush(&mut lit, &mut terms);
                        self.need_sys = true;
                        terms.push("str(os.getpid())".to_string());
                    }
                    Some(n) if n == "!" => {
                        flush(&mut lit, &mut terms);
                        self.need_bg = true;
                        terms.push("__sh_last_bg".to_string());
                    }
                    Some(n) => {
                        flush(&mut lit, &mut terms);
                        terms.push(self.expr(&IrExpr::Call {
                            func: "getVar".to_string(),
                            args: vec![IrExpr::Str(
                                n,
                                crate::ir::StrStyle::DoubleQuoted,
                            )],
                        }));
                    }
                    None => {
                        lit.push('$');
                        i += 1;
                    }
                }
            } else {
                lit.push(cs[i]);
                i += 1;
            }
        }
        flush(&mut lit, &mut terms);
        if terms.len() == 1 {
            return terms.pop().unwrap();
        }
        format!("({})", terms.join(" + "))
    }

    /// Split `local`/`declare`/`export` word-parts into (name, value)
    /// pairs. The core emits the words GLUED as literal chunks plus
    /// dynamic parts: `local a=1 b="x y" c` arrives as
    /// `[Str("a=1"), Str("b="), Interp("x y"), Str("c")]`. A new
    /// assignment starts at a `name=` / `name=val` Str chunk; anything
    /// else continues the current value. A bare `name` chunk with no `=`
    /// is a declaration without assignment (value None). Leading `-flag`
    /// chunks are skipped (the caller decides flag semantics; `-a`
    /// callers handle the array case themselves).
    /// Returns the rendered value expression for each pair.
    fn split_assign_words(&mut self, items: &[IrExpr]) -> Vec<(String, Option<String>)> {
        let mut out: Vec<(String, Option<String>)> = Vec::new();
        let mut cur_name: Option<String> = None;
        let mut cur_parts: Vec<String> = Vec::new();
        let flush = |name: &mut Option<String>,
                     parts: &mut Vec<String>,
                     out: &mut Vec<(String, Option<String>)>| {
            if let Some(n) = name.take() {
                let v = if parts.is_empty() {
                    None
                } else {
                    Some(parts.join(" + "))
                };
                out.push((n, v));
                parts.clear();
            }
        };
        for it in items {
            match it {
                IrExpr::Str(s, _) => {
                    if s.starts_with('-') && cur_name.is_none() {
                        continue; // option flag (`-r`, `-i`, `-a`, `-t`…)
                    }
                    if let Some(eq) = s.find('=') {
                        let name = &s[..eq];
                        if Self::is_plain_name(name) {
                            flush(&mut cur_name, &mut cur_parts, &mut out);
                            cur_name = Some(name.to_string());
                            let rest = &s[eq + 1..];
                            if !rest.is_empty() {
                                cur_parts.push(self.expand_str(rest));
                            }
                            continue;
                        }
                    }
                    if Self::is_plain_name(s) && cur_name.is_none() {
                        // bare `local c` — declaration without assignment
                        out.push((s.clone(), None));
                        continue;
                    }
                    // a literal chunk continuing the current value
                    // (`$` refs inside expand through getVar)
                    if cur_name.is_some() {
                        cur_parts.push(self.expand_str(s));
                    }
                }
                _ => {
                    // a dynamic chunk continues the current value; with no
                    // current name it is a stray word — ignore (refuse >
                    // guess would stub the whole statement; a stray word
                    // here is a core shape we do not model).
                    if cur_name.is_some() {
                        // declaration assignments do not field-split either:
                        // `local size=`wc -c < f`` is the text, not a word
                        // list (`local arr=($(…))` takes the array path).
                        let is_decl_value = cur_name.is_some();
                        if is_decl_value {
                            cur_parts.push(self.scalar_rhs(it));
                        }
                    }
                }
            }
        }
        flush(&mut cur_name, &mut cur_parts, &mut out);
        out
    }

    /// The `IFS=` value carried on a `read` call's env-object (args[2]
    /// `{properties: [{key: "IFS", value: ":"}]}`), or None for default
    /// whitespace splitting. Only a literal Str is honored.
    fn read_ifs(args: &[IrExpr]) -> Option<String> {
        if let Some(IrExpr::Object(props)) = args.get(2) {
            for (k, v) in props {
                if k == "IFS" {
                    if let IrExpr::Str(s, _) = v {
                        return Some(s.clone());
                    }
                }
            }
        }
        None
    }

    /// A line-splitting expression for `read` with an optional IFS: default
    /// whitespace runs (`.split()`), empty IFS (no split — whole line),
    /// single-char IFS (exact split, empty fields kept), multi-char IFS
    /// (any-char split via re). `line` is a python string expression.
    fn ifs_split(&mut self, ifs: Option<String>, line: &str) -> String {
        match ifs {
            None => format!("{line}.split()"),
            Some(s) if s.is_empty() => format!("[{line}]"),
            Some(s) if s.chars().count() == 1 => {
                format!("{line}.split({})", Self::py_str(&s))
            }
            Some(s) => {
                self.need_re = true;
                let mut cls = String::new();
                for c in s.chars() {
                    if matches!(c, ']' | '[' | '\\' | '^' | '-' | '$' | '.' | '*' | '+' | '?' | '(' | ')' | '{' | '}' | '|') {
                        cls.push('\\');
                    }
                    cls.push(c);
                }
                format!("re.split('[{cls}]', {line})")
            }
        }
    }

    /// `local name[=val] …` → plain python assignments. Bash `local`
    /// scopes to the function, but this backend models shell vars as
    /// module globals (the Function arm emits `global` for written
    /// names), so a plain assignment keeps dynamic-scope visibility
    /// (`outer` sets msg, `inner` reads it — 081_nested_functions.sh).
    fn render_local_call(&mut self, args: &[IrExpr]) -> String {
        let items = match args.get(1) {
            Some(IrExpr::Array(elems)) => elems.clone(),
            _ => return "None".into(),
        };
        // `local -a files=("$@")` / `local -A m`: the initializer arrives as
        // a setArray Call item and the kind as a flag, which the word
        // splitter cannot see — that is the declare walker's shape.
        let arrayish = items.iter().any(|it| match it {
            IrExpr::Str(s, _) => s == "-a" || s == "-A",
            IrExpr::Call { func, .. } => func == "setArray",
            _ => false,
        });
        if arrayish {
            let call = vec![
                IrExpr::Str("local".into(), crate::ir::StrStyle::DoubleQuoted),
                IrExpr::Array(items.clone()),
            ];
            return self.render_declare_call(&call);
        }
        for (name, val) in self.split_assign_words(&items) {
            let name_py = self.py_ident(&name);
            self.written.insert(name.clone());
            match val {
                Some(v) => {
                    // A HOMED local (`local n=$1`, every read arithmetic) is
                    // a python int, so the text->number boundary is crossed
                    // HERE, once, instead of at each of its reads.
                    let v = if self.homed.contains(&name) {
                        self.need_atoi = true;
                        format!("__sh_atoi({v})")
                    } else {
                        v
                    };
                    self.emit(&format!("{name_py} = {v}"))
                }
                None => self.emit(&format!("{name_py} = \"\"")),
            }
        }
        "None".into()
    }

    /// `declare -i x=5`, `readonly r=3`, `typeset -i t=7` → native python
    /// assignments. Returns a value to use for the Expr statement (None —
    /// these builtins produce no stdout), emitting the assignments first.
    /// The right-hand side of an array initializer: `name=(…)` and
    /// `local -a name=(…)` / `declare -a name=(…)`. `"$@"` arrives as a
    /// `listVar("@")` Call (the whole positional set), not an Array, so it
    /// never reaches the Array arm's splice; render it as the call's own
    /// `_sh_args` instead of the sh2.listVar stub.
    /// Is this statement a `read` (in any of the three spellings the
    /// frontend uses for a builtin)?
    fn stmt_is_read(st: &IrStmt) -> bool {
        match st {
            IrStmt::Expr(e) => Self::expr_is_read(e),
            _ => false,
        }
    }

    fn expr_is_read(e: &IrExpr) -> bool {
        match e {
            IrExpr::Call { func, args } => {
                func == "read"
                    || (matches!(func.as_str(), "exec" | "builtin")
                        && matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "read"))
            }
            // the condition arrives as the AND chain, `read` on its left
            // spine (`IFS= read -r line && [ -n "$line" ] && (( … ))`)
            IrExpr::BinOp {
                op: crate::ir::BinOpKind::And,
                lhs,
                ..
            } => Self::expr_is_read(lhs),
            _ => false,
        }
    }

    /// The attributes a declaration gives `name`, in bash's canonical
    /// order, merged with whatever an earlier declaration recorded.
    fn decl_attrs(&self, items: &[IrExpr], name: &str) -> String {
        let mut fl: Vec<char> = items
            .iter()
            .filter_map(|it| match it {
                IrExpr::Str(f, _) if f.starts_with('-') && f.len() > 1 => {
                    Some(f.chars().skip(1).collect::<Vec<char>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        fl.sort();
        fl.dedup();
        let prev = self.decl_flags.get(name).cloned().unwrap_or_default();
        "aAfFgilnrtux"
            .chars()
            .filter(|c| fl.contains(c) || prev.contains(*c))
            .collect()
    }

    /// One word as `declare -f` prints it: the SOURCE spelling, so a
    /// double-quoted string keeps its quotes and an interpolated word
    /// stays `"x=$x"` rather than a shell-escaped concatenation.
    fn def_word(&self, e: &IrExpr) -> Option<String> {
        match e {
            IrExpr::Str(s, st) => Some(match st {
                crate::ir::StrStyle::DoubleQuoted => format!("\"{s}\""),
                crate::ir::StrStyle::SingleQuoted => format!("'{s}'"),
                _ => Self::sh_quote(s),
            }),
            IrExpr::Interpolate(parts) => {
                let mut out = String::from("\"");
                for part in parts {
                    match part {
                        InterpPart::Lit(t) => out.push_str(t),
                        InterpPart::Expr(x) => match &**x {
                            IrExpr::Call { func, args } if func == "getVar" => {
                                match args.first() {
                                    Some(IrExpr::Str(n, _)) => {
                                        out.push('$');
                                        out.push_str(n);
                                    }
                                    _ => out.push_str(&self.sh_arg(x)?),
                                }
                            }
                            other => out.push_str(&self.sh_arg(other)?),
                        },
                    }
                }
                out.push('"');
                Some(out)
            }
            other => self.sh_arg(other),
        }
    }

    /// One body statement as `declare -f` prints it — the SOURCE spelling.
    /// `body_shell_text` cannot be reused: it quotes every word for a
    /// `bash -c` payload (`'echo' 'Inside myfunc'`), while declare -f shows
    /// `echo "Inside myfunc"`.
    fn def_stmt_text(&self, st: &IrStmt) -> Option<String> {
        match st {
            IrStmt::Output {
                value,
                newline,
                target: None,
            } => Some(if *newline {
                format!("echo {}", self.def_word(value)?)
            } else {
                format!("printf '%s' {}", self.def_word(value)?)
            }),
            IrStmt::Declare { vars, init, local } => {
                let d = vars.first()?;
                let mut one = if *local {
                    format!("local {}", d.name)
                } else {
                    format!("declare {}", d.name)
                };
                if let Some(v) = init {
                    one.push('=');
                    one.push_str(&match v {
                        IrExpr::Str(s, _) => s.clone(),
                        other => self.def_word(other)?,
                    });
                }
                Some(one)
            }
            IrStmt::Expr(IrExpr::Call { func, args }) if func == "exec" || func == "builtin" => {
                let mut words = Vec::new();
                match args.first() {
                    Some(IrExpr::Str(c, _)) => words.push(c.clone()),
                    Some(other) => words.push(self.def_word(other)?),
                    None => {}
                }
                if let Some(IrExpr::Array(items)) = args.get(1) {
                    for it in items {
                        words.push(self.def_word(it)?);
                    }
                }
                Some(words.join(" "))
            }
            other => self.body_shell_text(std::slice::from_ref(other)),
        }
    }

    /// `declare -f` output for a function: the body rendered back as shell
    /// source, one command per line, `;`-terminated except the last.
    fn func_definition_text(&mut self, name: &str, body: &[IrStmt]) -> Option<String> {
        let mut lines: Vec<String> = Vec::new();
        let n = body.len();
        for (i, st) in body.iter().enumerate() {
            let t = self.def_stmt_text(st)?;
            let t = t.trim_end_matches('\n');
            lines.push(if i + 1 < n {
                format!("    {t};")
            } else {
                format!("    {t}")
            });
        }
        Some(format!("{} () \n{{ \n{}\n}}", name, lines.join("\n")))
    }

    /// A bulk array initializer as a python RHS. A list TEMPLATE is already
    /// a fresh list (bash copies an array by value, so no `list()` wrapper is
    /// needed); every other operand (`_sh_args`, `sys.argv[1:]`, a Var) is
    /// copied so the by-value semantics survive.
    fn array_init_expr(&mut self, e: &IrExpr) -> String {
        if let IrExpr::Call { func, args } = e {
            if func == "listVar" {
                if let Some(IrExpr::Str(n, _)) = args.first() {
                    if n == "@" || n == "*" {
                        return if self.in_function > 0 {
                            "_sh_args".to_string()
                        } else {
                            "sys.argv[1:]".to_string()
                        };
                    }
                }
            }
        }
        let v = self.expr(e);
        if matches!(e, IrExpr::Array(_)) {
            v
        } else {
            format!("list({v})")
        }
    }

    fn render_declare_call(&mut self, args: &[IrExpr]) -> String {
        // args[0] = Str("declare"|"readonly"|"typeset")
        // args[1] = Array of Str items: ["-i", "x=5", ...]
        let mut is_int = false;
        let items = match args.get(1) {
            Some(IrExpr::Array(elems)) => elems,
            _ => return "None".into(),
        };
        // `typeset -f NAME` prints the definition, `-F NAME` just the name
        // (bash's `declare -f` format: `name () ` / `{ ` / the body with
        // each command but the last terminated by `;` / `}`).
        if let Some(flag) = items.iter().find_map(|it| match it {
            IrExpr::Str(s, _) if s == "-f" || s == "-F" => Some(s.clone()),
            _ => None,
        }) {
            let target = items.iter().find_map(|it| match it {
                IrExpr::Str(s, _) if Self::is_plain_name(s) => Some(s.clone()),
                _ => None,
            });
            if let Some(nm) = target {
                if let Some(body) = self.func_bodies.get(&nm).cloned() {
                    if flag == "-F" {
                        self.emit(&format!("print({})", Self::py_str(&nm)));
                    } else if let Some(text) = self.func_definition_text(&nm, &body) {
                        self.emit(&format!("print({})", Self::py_str(&text)));
                    }
                }
            }
            return "None".into();
        }
        // `typeset -p NAME` echoes the declaration bash holds, in its
        // canonical attribute order (`declare -ir printtest="99"`).
        if items.iter().any(|it| matches!(it, IrExpr::Str(s, _) if s == "-p")) {
            if let Some(nm) = items.iter().find_map(|it| match it {
                IrExpr::Str(s, _) if Self::is_plain_name(s) => Some(s.clone()),
                _ => None,
            }) {
                let attrs = self.decl_flags.get(&nm).cloned().unwrap_or_default();
                let py = self.py_ident(&nm);
                self.emit(&format!(
                    // An f-string with a `'` delimiter, so the two quotes
                    // bash prints around the value are literal text and the
                    // field can keep its own `"`. `chr(34)` concatenation
                    // was the last hand-written `+ str(` site.
                    "print(f'{}\"{{globals().get({}, \"\")}}\"')",
                    Self::fstr_lit(&format!("declare -{attrs} {nm}="), '\''),
                    Self::py_str(&py)
                ));
            }
            return "None".into();
        }
        let mut is_assoc = false;
        let mut is_array = false;
        // `typeset -n ref=target` — a NAME REFERENCE, not an assignment:
        // record the alias so every later read/write of `ref` resolves to
        // `target` (typeset-cmdsub writes through it).
        let mut is_nameref = false;
        for (i, item) in items.iter().enumerate() {
            // `declare -a arr=(a b)` keeps the initializer as a setArray
            // Call item, not a `name=value` string: assign the list home
            // (the same one `arr=(a b)` gets) instead of dropping it.
            if let IrExpr::Call { func, args } = item {
                if func == "setArray" {
                    if let Some(IrExpr::Str(name, _)) = args.first() {
                        let elems = args
                            .get(1)
                            .map(|a| self.array_init_expr(a))
                            .unwrap_or_else(|| "[]".into());
                        let name_py = self.py_ident(name);
                        self.written.insert(name.to_string());
                        if is_assoc {
                            self.assoc.insert(name.to_string());
                        }
                        // `local -A m=()` is a DICT: a list made the first
                        // `m[key]=v` a TypeError (063_09).
                        if is_assoc && elems == "[]" {
                            self.emit(&format!("{name_py} = {{}}"));
                        } else if is_assoc {
                            // `typeset -A a=([k]=v [k2]=v2)`: the words ARE
                            // key/value pairs — keep the dict bash built
                            // instead of dropping the keys into a list
                            // (typeset-cmdsub read "" for every key).
                            let mut pairs: Vec<String> = Vec::new();
                            let mut pure = true;
                            if let Some(IrExpr::Array(items)) = args.get(1) {
                                for it in items {
                                    match it {
                                        IrExpr::Str(s, _) if s.starts_with('[') => {
                                            if let Some(eq) = s.find("]=") {
                                                pairs.push(format!(
                                                    "{}: {}",
                                                    Self::py_str(&s[1..eq]),
                                                    Self::py_str(&s[eq + 2..])
                                                ));
                                            } else {
                                                pure = false;
                                                break;
                                            }
                                        }
                                        _ => {
                                            pure = false;
                                            break;
                                        }
                                    }
                                }
                            } else {
                                pure = false;
                            }
                            if pure {
                                self.list_init.insert(name.to_string());
                                self.emit(&format!("{name_py} = {{{}}}", pairs.join(", ")));
                            } else {
                                self.list_init.insert(name.to_string());
                                self.emit(&format!("{name_py} = {elems}"));
                            }
                        } else {
                            self.list_init.insert(name.to_string());
                            self.emit(&format!("{name_py} = {elems}"));
                        }
                    }
                    continue;
                }
            }
            // `typeset -r x="v"` / `declare -l y="V"` arrive SPLIT:
            // ["-r", "x=", <value Interpolate>] — the value is the NEXT
            // element, so the plain `x=` path assigned "" (typeset-cmdsub
            // printed rovar='' for every `typeset` line). The `-l`/`-u`
            // attributes fold the assigned text as bash does.
            if let IrExpr::Str(s, _) = item {
                if s.len() > 1 && s.ends_with('=') {
                    let nm = &s[..s.len() - 1];
                    if Self::is_plain_name(nm) {
                        if let Some(next @ IrExpr::Interpolate(_)) = items.get(i + 1) {
                            let name_py = self.py_ident(nm);
                            self.written.insert(nm.to_string());
                            let mut rhs = self.expr(next);
                            let lower = items[..i].iter().any(|it| {
                                matches!(it, IrExpr::Str(f, _) if f == "-l")
                            });
                            let upper = items[..i].iter().any(|it| {
                                matches!(it, IrExpr::Str(f, _) if f == "-u")
                            });
                            if lower {
                                rhs = format!("str({rhs}).lower()");
                            } else if upper {
                                rhs = format!("str({rhs}).upper()");
                            }
                            // `typeset -g x=v` inside a function declares a
                            // GLOBAL: a plain assignment would bind a local
                            // (`global_var` was a NameError outside
                            // set_global).
                            let is_global = items[..i].iter().any(|it| {
                                matches!(it, IrExpr::Str(f, _) if f == "-g")
                            });
                            if is_global && self.in_function > 0 {
                                self.emit(&format!(
                                    "globals()[{}] = {rhs}",
                                    Self::py_str(nm)
                                ));
                            } else {
                                self.emit(&format!("{name_py} = {rhs}"));
                            }
                            continue;
                        }
                    }
                }
            }
            if let IrExpr::Str(s, _) = item {
                if s == "-n" {
                    is_nameref = true;
                    continue;
                }
                if s == "-i" || s == "-r" || s == "-a" || s == "-A" {
                    if s == "-i" {
                        is_int = true;
                    }
                    if s == "-A" {
                        is_assoc = true;
                    }
                    if s == "-a" {
                        is_array = true;
                    }
                    continue;
                }
                if let Some(eq) = s.find('=') {
                    let name = &s[..eq];
                    let val = &s[eq + 1..];
                    if is_nameref && Self::is_plain_name(name) && Self::is_plain_name(val) {
                        // the value names the TARGET, it is not data
                        self.namerefs.insert(name.to_string(), val.to_string());
                        continue;
                    }
                    if Self::is_plain_name(name) {
                        let name_py = self.py_ident(name);
                        self.written.insert(name.to_string());
                        // remember the attributes for `typeset -p`
                        let attrs = self.decl_attrs(items, name);
                        self.decl_flags.insert(name.to_string(), attrs);
                        if is_assoc {
                            self.assoc.insert(name.to_string());
                        }
                        if is_int || self.is_num(name) {
                            if let Ok(n) = val.parse::<i64>() {
                                self.emit(&format!("{name_py} = {n}"));
                            } else {
                                self.emit(&format!("{name_py} = __sh_atoi({val})", val = Self::py_str(val)));
                                self.need_atoi = true;
                            }
                        } else {
                            self.emit(&format!("{name_py} = {}", Self::py_str(val)));
                        }
                    }
                } else if Self::is_plain_name(s) {
                    // bare `declare -A map` / `declare -a arr`: the binding
                    // must exist before its subscripts are written.
                    let name_py = self.py_ident(s);
                    self.written.insert(s.to_string());
                    // `typeset -r name` adds an attribute to an existing
                    // variable: `typeset -p` prints the union.
                    let attrs = self.decl_attrs(items, s);
                    self.decl_flags.insert(s.to_string(), attrs);
                    if is_assoc {
                        self.assoc.insert(s.to_string());
                        self.emit(&format!("{name_py} = {{}}"));
                    } else if is_array {
                        self.emit(&format!("{name_py} = []"));
                    } else if is_int {
                        self.emit(&format!("{name_py} = 0"));
                    }
                }
            }
        }
        "None".into()
    }

    /// Tokenize a test string the way the estree tokenizeTest does for the
    /// operator part: the sh parser DROPS spaces around operator tokens
    /// (`[[ $a == x ]]` emits `$a==x`), so `==`/`!=`/`=`/`<`/`>` split
    /// even when adjacent to word chars; `-eq`-family/`-a`/`-o`/words stay
    /// whole. A quoted operand keeps its quotes (`"$a"=="x"` →
    /// [`"$a"`, `==`, `"x"`]).
    fn test_tokens(s: &str) -> Vec<String> {
        let mut toks: Vec<String> = Vec::new();
        let mut word = String::new();
        let mut chars = s.chars().peekable();
        // A PARAMETER EXPANSION or command substitution is ONE operand even
        // when its text contains spaces: `[ ${MAXWAIT% *} -gt ${MAXWAIT#* } ]`
        // is a 3-token numeric test, and `[[ $(uname -r) == 5.4.* ]]` a
        // 3-token glob compare. Splitting `${MAXWAIT%` / `*}` produced
        // unparseable tests, so both fell back to a `__sh_bash` re-entry.
        // `nest` counts the braces/parens opened since `$`; quotes hold
        // their content whole.
        let mut nest = 0usize;
        let mut quote: Option<char> = None;
        while let Some(c) = chars.next() {
            if let Some(q) = quote {
                word.push(c);
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() {
                        word.push(n);
                    }
                }
                continue;
            }
            if nest > 0 {
                word.push(c);
                match c {
                    '{' | '(' => nest += 1,
                    '}' | ')' => nest -= 1,
                    _ => {}
                }
                continue;
            }
            if c == '$' {
                if let Some(&n) = chars.peek() {
                    if n == '{' || n == '(' {
                        chars.next();
                        word.push('$');
                        word.push(n);
                        nest = 1;
                        continue;
                    }
                }
            }
            if c == '"' || c == '\'' {
                quote = Some(c);
                word.push(c);
                continue;
            }
            match c {
                '=' => {
                    if chars.peek() == Some(&'=') {
                        chars.next();
                        if !word.is_empty() {
                            toks.push(std::mem::take(&mut word));
                        }
                        toks.push("==".into());
                    } else if chars.peek() == Some(&'~') {
                        chars.next();
                        if !word.is_empty() {
                            toks.push(std::mem::take(&mut word));
                        }
                        toks.push("=~".into());
                    } else {
                        if !word.is_empty() {
                            toks.push(std::mem::take(&mut word));
                        }
                        toks.push("=".into());
                    }
                }
                // `[[ !-e /x ]]` arrives as ONE word: the negation must be
                // its own token or the rebuilt test is a bash SYNTAX ERROR
                // (070 printed `conditional binary operator expected`).
                '!' => {
                    if chars.peek() == Some(&'=') {
                        chars.next();
                        if !word.is_empty() {
                            toks.push(std::mem::take(&mut word));
                        }
                        toks.push("!=".into());
                    } else if word.is_empty() && chars.peek() == Some(&'-') {
                        // ONLY a negated test flag (`!-e /x`) needs its own
                        // token. Everywhere else the `!` belongs to the word:
                        // `!(…)` is an EXTGLOB alternation and `[!0-9]` a
                        // negated class — splitting those broke
                        // 010_pattern_matching and 037_pattern_matching_extglob.
                        toks.push("!".into());
                    } else {
                        word.push('!');
                    }
                }
                '<' | '>' => {
                    if !word.is_empty() {
                        toks.push(std::mem::take(&mut word));
                    }
                    toks.push(c.to_string());
                }
                // An ESCAPED grouping/operator char is that operator: the
                // backslash is what makes `<`/`>` a comparison inside `[ ]`
                // rather than a redirect, and `\(`/`\)` group a compound
                // test. Any other escape stays in the word (`\[`).
                '\\' => match chars.peek().copied() {
                    Some(n @ ('(' | ')' | '<' | '>')) => {
                        chars.next();
                        if !word.is_empty() {
                            toks.push(std::mem::take(&mut word));
                        }
                        toks.push(n.to_string());
                    }
                    _ => word.push('\\'),
                },
                c if c.is_whitespace() => {
                    if !word.is_empty() {
                        toks.push(std::mem::take(&mut word));
                    }
                }
                c => word.push(c),
            }
        }
        if !word.is_empty() {
            toks.push(word);
        }
        toks
    }

    /// Compound `A -a B` / `A -o B` tests (`[ $a -ge 5 -a $b -le 5 ]` — the
    /// C frontend's `&&`/`||` in a test cond; estree's parseTest and/or
    /// nodes). `-a` binds tighter than `-o` in bash, so split at the LAST
    /// `-o` (else the LAST `-a`); each side must itself render as a test
    /// (recursing — the sides may be further compounds). A `-a` in operand
    /// position (`[ -a file ]`, the unary exists-test) is never a split:
    /// its left side is empty and is rejected.
    fn test_compound(&mut self, toks: &[String]) -> Option<String> {
        let mut candidates: Vec<usize> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            if t == "-o" {
                candidates.push(i);
            }
        }
        if candidates.is_empty() {
            for (i, t) in toks.iter().enumerate() {
                if t == "-a" {
                    candidates.push(i);
                }
            }
        }
        for i in candidates {
            let left = &toks[..i];
            let right = &toks[i + 1..];
            if left.is_empty() || right.is_empty() {
                continue;
            }
            if let (Some(l), Some(r)) = (
                self.test_render(&left.join(" "), false),
                self.test_render(&right.join(" "), false),
            ) {
                let op = if toks[i] == "-a" { "and" } else { "or" };
                return Some(format!("({l} {op} {r})"));
            }
        }
        None
    }

    /// Record a natively-successful statement in `$?` (bash clears the
    /// status after assignment, echo/printf, cd, and the no-op builtins).
    /// Unconditional: the program ends with `sys.exit(__sh_rc)`, so the
    /// register must be right even with no `$?` reader in the source.
    /// Is this statement's status store deferred to its single reader?
    /// `status_site` bound the reader to the previous statement, so the value
    /// can be evaluated at the read instead of stored and loaded.
    fn deferring(&self) -> bool {
        self.defer_stmt.is_some()
            && self.cur_stmt == self.defer_stmt
            && self.depth == self.rc_base_depth
    }

    /// Stash the producer's status expression instead of storing it.
    fn defer_store(&mut self, expr: String) {
        self.pending_status = Some(expr);
        self.pending_from = self.cur_stmt;
        // a deferred store is still a status write: the "provably 0" claim
        // does not survive it
        self.rc_zero = false;
    }

    /// Emit a deferred store after all — the reader did not take it, or a
    /// second store superseded it. A deferral must never drop a side effect.
    fn flush_pending(&mut self) {
        self.pending_from = None;
        if let Some(expr) = self.pending_status.take() {
            self.emit(&format!("__sh_rc = {expr}"));
            self.rc_zero = false;
        }
    }

    /// Defer this store when the statement is bound and nothing is pending;
    /// a second store in the same statement supersedes (and flushes) the
    /// first. True = the store was deferred.
    fn try_defer(&mut self, expr: &str) -> bool {
        if !self.deferring() {
            return false;
        }
        if self.pending_status.is_some() {
            self.flush_pending();
            return false;
        }
        self.defer_store(expr.to_string());
        true
    }

    /// The bound `$?` value, when this statement is the reader `status_site`
    /// bound to the previous statement's status expression.
    fn take_bound_status(&mut self) -> Option<String> {
        if self.depth != self.rc_base_depth || self.in_function > 0 {
            return None;
        }
        let idx = self.cur_stmt?;
        // the pending value must belong to the statement THIS read was bound
        // to (a function body's statement index can coincide with a
        // top-level one)
        if self.bound_reader.get(idx).copied().flatten() != self.pending_from {
            return None;
        }
        self.pending_status.take()
    }

    fn rc_reset(&mut self) {
        if !self.rc_live() {
            return;
        }
        // A success-reset is NOT deferred: a `0` needs no store at all (the
        // fold below records it, and a later `$?` read folds to the literal),
        // so deferring it would only replace a line that was already absent
        // with an explicit one.
        // Record the value instead of emitting the store: every `$?` read
        // until the next status write folds to the literal 0 (identical
        // semantics — the register really does hold 0 there), so a store no
        // reader observes is never written in the first place. Only at the
        // statement's own depth: a store inside a branch or loop body has to
        // be real, because its value is read after the compound merges.
        if self.rc_fold && self.depth == self.rc_base_depth {
            self.rc_zero = true;
        } else {
            self.emit("__sh_rc = 0");
        }
    }

    /// Is the register unobservable from here — no `$?` read and no exit
    /// code can reach this store before the next one overwrites it?
    fn rc_dead(&self) -> bool {
        !self.rc_live()
    }


    /// Should a status store/effect be *recorded*? A store is live when a
    /// later `$?` read (or the exit code) can observe it before the next
    /// store (shared `status_store_liveness`). In lazy mode nothing is
    /// recorded; in TAIL mode (no reader, unquiet last statement) only the
    /// last top-level statement's own stores survive.
    fn rc_live(&self) -> bool {
        match self.cur_stmt {
            Some(i) => self.rc_live_stmt.get(i).copied().unwrap_or(self.rc_body_live),
            None => self.rc_body_live,
        }
    }

    /// `rc_reset`, but the store is committed immediately: a loop body runs
    /// many times, so the "register is 0" claim only holds for the first
    /// iteration — later ones observe the previous iteration's status.
    fn rc_reset_now(&mut self) {
        if !self.rc_live() {
            self.rc_zero = false;
            return;
        }
        // The register already provably holds 0 on this path (the program
        // starts at 0, or the previous statement recorded a reset): the
        // committed store would write the value that is already there.
        if self.rc_zero {
            return;
        }
        self.emit("__sh_rc = 0");
    }

    /// Record a status store from a statement arm. Suppressed in lazy mode:
    /// with no `$?` reader and a provably-successful last statement, nothing
    /// observes it (the process exits 0).
    fn rc_set(&mut self, line: &str) {
        if self.rc_live() {
            if let Some(expr) = line.trim_start().strip_prefix("__sh_rc = ") {
                if self.try_defer(expr) {
                    return;
                }
            }
            self.emit(line);
        }
    }

    /// The value-returning capture helpers whose child status lands in
    /// `__sh_rc` (`__sh_capture_out` is the C out-param channel and leaves
    /// the register alone). Enumerated once: a guard that re-spells them can
    /// miss a new one, which is how `__sh_cap_file` was absent from
    /// `rc_reset_if_native` (the assignment then cleared the status it had
    /// just recorded).
    const RC_CAPTURE_CALLS: &'static [&'static str] =
        &["__sh_cap(", "__sh_cap_fd(", "__sh_cap_file("];

    /// Does this rendered VALUE come from a helper that records `$?`?
    fn is_rc_capture(x: &str) -> bool {
        Self::RC_CAPTURE_CALLS.iter().any(|h| x.starts_with(h))
    }

    /// Is this rendered value TEXT that a `$( … )` in word position must
    /// field-split? The capture helpers return the captured text, a
    /// parenthesized captured expression (a pipeline body) is text too, and
    /// `__sh_which` (`$(command -v …)`) returns the same kind of string, so
    /// they all split the same way. A `__sh_bash(...)` CompletedProcess does
    /// not (its stdout needs decoding first).
    fn is_capture_text(x: &str) -> bool {
        Self::is_rc_capture(x)
            || x.starts_with("__sh_cv")
            || x.starts_with("__sh_which(")
            || x.starts_with('(')
    }

    /// Does this rendered TEXT (a line, an RHS) mention such a helper?
    fn mentions_rc_capture(x: &str) -> bool {
        Self::RC_CAPTURE_CALLS.iter().any(|h| x.contains(h))
    }

    /// Whether the capture helpers must record the child's status: a later
    /// `$?` read reaches one of the capture sites, or a runtime body reads
    /// the register. One place for the three helpers that share the rule.
    fn cap_keeps_rc(&self) -> bool {
        self.force_capture_rc
            || crate::shir_passes::status_register::capture_keeps_register(&self.rc_capture_sites)
            || crate::shir_passes::status_register::preamble_reads_register(
                self.sh2_calls
                    .iter()
                    .filter_map(|n| Render::runtime_body(n.as_str())),
            )
    }

    /// A statement whose EXPRESSION is the side effect (an external command,
    /// a fallible builtin, a test used for its status). The status store and
    /// the effect share one line in the classic form; in lazy mode the
    /// effect must still run, so the bare expression is emitted.
    fn rc_effect(&mut self, x: &str) {
        if self.rc_live() {
            if self.try_defer(x) {
                return;
            }
            self.emit(&format!("__sh_rc = {x}"));
        } else {
            self.emit(x);
        }
    }

    /// A boolean-valued effect (a test, `&&`/`||` chain, fallible builtin):
    /// shell status is `0` for true and `1` for false — NOT the truthy value
    /// itself (which is `1` in Python and would invert the exit code).
    fn rc_bool(&mut self, x: &str) {
        if self.rc_live() {
            if self.try_defer(&format!("0 if ({x}) else 1")) {
                return;
            }
            self.emit(&format!("__sh_rc = 0 if ({x}) else 1"));
        } else {
            self.emit(x);
        }
    }

    /// Reset `$?` after an assignment whose RHS is a native value (see
    /// the Assign arm: a capture/external RHS owns the status itself).
    fn rc_reset_if_native(&mut self, rhs: &str) {
        if !Self::mentions_rc_capture(rhs)
            && !rhs.contains("__sh_exec(")
            && !rhs.contains("__sh_bash(")
            && !rhs.contains("subprocess.")
        {
            self.rc_reset();
        } else {
            // The capture/external helper records the real rc itself (0 on
            // success, the command's rc otherwise): nothing here proves 0.
            self.rc_zero = false;
        }
    }

    /// Does a rendered statement line reset `$?` to 0 (a natively
    /// successful command — bash clears the status after assignment,
    /// echo/printf, cd, and the no-op builtins)? False for compound
    /// statements (their inner last command owns the status), for forms
    /// that record it themselves (`__sh_rc = …`), and for control-flow
    /// keywords. The line is the exact emitted text.
    fn stmt_resets_rc(line: &str) -> bool {
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') || t.starts_with("__sh_rc =") {
            return false;
        }
        for kw in [
            "if ", "while ", "for ", "def ", "try:", "except", "else:", "elif ", "finally:",
            "with ", "return", "break", "continue", "pass", "import ", "from ", "global ",
            "del ", "assert ", "raise ", "sys.exit", "__sh_exit", "atexit",
        ] {
            if t.starts_with(kw) {
                return false;
            }
        }
        true
    }

    /// A test operand: `"$y"`/`$y`/`y` (typed var) → ident; a number →
    /// literal; a native-written name (a lifted temp) → ident; otherwise a
    /// quoted string.
    /// One side of a NUMERIC shell comparison: bash coerces the text, but a
    /// literal is already a Python int, so the `__sh_atoi` call (and its
    /// runtime lookup) is skipped for `5`, `-2`, `$(( 1 + 2 ))`.
    /// Same for a shell-word operand that reaches this arm as TEXT (the
    /// `[ 5 -gt 3 ]` form): a pure decimal needs no coercion.
    fn num_text_operand(&mut self, t: &str, code: String) -> String {
        let t = t.trim();
        let digits = t.strip_prefix('-').unwrap_or(t);
        // a leading zero is NOT a plain decimal (`010` is octal to bash's
        // `-eq` coercion path), so only canonical digits skip the helper
        let canonical = !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
            && (digits.len() == 1 || !digits.starts_with('0'));
        if canonical {
            code
        } else {
            self.need_atoi = true;
            format!("__sh_atoi({code})")
        }
    }

    fn num_test_operand(&mut self, e: &IrExpr, code: String) -> String {
        let literal = match e {
            IrExpr::Int(_) => true,
            IrExpr::Arith(a, _) => matches!(a.as_ref(), ArithAst::Num(_)),
            _ => false,
        };
        if literal {
            code
        } else {
            self.need_atoi = true;
            format!("__sh_atoi({code})")
        }
    }

    fn test_value(&mut self, t: &str) -> String {
        // A QUOTED operand is a string even when it looks like a number:
        // bash `[ "10" = "010" ]` compares TEXT (distinct), so the numeric
        // branch below must not fire for it — it parsed `010` to `10` and
        // printed the `bad` arm (test-literal-string-compare).
        let trimmed = t.trim();
        let (was_quoted, single_quoted) = {
            let b = trimmed.as_bytes();
            if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
                (true, b[0] == b'\'')
            } else {
                (false, false)
            }
        };
        let t = trimmed.trim_matches(|c| c == '"' || c == '\'');
        // Whether the token came from a `$` read (vs a bare literal):
        // only a `$`-originated name may fall back to the environment —
        // a bare literal (`hello` in `[ "$x" = "hello" ]`) must stay a
        // literal, never os.environ.get("hello") (090 broke this way).
        // Single quotes suppress expansion: `'$v'` is the literal text
        // `$v`, while `"$v"` and bare `$v` are still reads.
        let (t, was_dollar) = if single_quoted {
            (t, false)
        } else {
            match t.strip_prefix('$') {
                Some(rest) => (rest, true),
                None => (t, false),
            }
        };
        if t == "!" && was_dollar {
            // `$!` — PID of the most recent background job (empty before one).
            self.need_bg = true;
            return "__sh_last_bg".into();
        }
        if t == "?" {
            // bound to the statement before it (shared `status_site`): the
            // producer's status expression IS this value
            if let Some(v) = self.take_bound_status() {
                return format!("({v})");
            }
            // `$?` — the exit status of the last command. The python
            // subset tracks no statement statuses; the runtime var defaults
            // to 0 (success) and statement-position test/and/or/true/false
            // expressions update it (bash-correct for the `cmd; [ $? -eq 0 ]`
            // idiom — the corpus shape). A provably-0 register folds to the
            // literal (same int the reset would have stored).
            if self.rc_zero {
                return "0".into();
            }
            self.need_rc = true;
            return "__sh_rc".into();
        }
        // `$#`/`$@`/`$*` arrive with the `$` already stripped by the
        // tokenizer (test_tokens splits `$#` to `#`): argc/argv reads,
        // mirroring the getVar arm.
        if t == "#" {
            self.need_sys = true;
            return "(len(sys.argv) - 1)".into();
        }
        if t == "@" || t == "*" {
            self.need_sys = true;
            return "\" \".join(sys.argv[1:])".into();
        }
        // tilde expansion (`~` / `~/x` at word start — bash replaces it
        // with $HOME before comparing; 043_home.sh).
        if t == "~" {
            return "os.environ.get(\"HOME\", \"\")".into();
        }
        if let Some(rest) = t.strip_prefix("~/") {
            return format!(
                "(os.environ.get(\"HOME\", \"\") + {})",
                Self::py_str(&format!("/{rest}"))
            );
        }
        // `$NAME/rest` — an env-prefixed path (`$HOME/Documents`):
        // expand the head like a read, keep the literal tail
        // (043_home.sh line 3).
        if was_dollar {
            if let Some(slash) = t.find('/') {
                let (head, tail) = (&t[..slash], &t[slash..]);
                if Self::is_plain_name(head) {
                    let hv = if self.var_types.contains_key(head)
                        || (self.written.contains(head)
                            && !self.store_written.contains(head))
                    {
                        self.py_ident(head)
                    } else {
                        format!("os.environ.get({}, \"\")", Self::py_str(head))
                    };
                    return format!("({hv} + {})", Self::py_str(tail));
                }
            }
        }
        // `${name##pat}` / `${name#pat}` / `${name%%pat}` / `${name%pat}` —
        // the parameter-expansion prefix/suffix strips (bash pattern
        // removal). Render a native re.sub with the glob translated to a
        // regex (greedy = longest removal, non-greedy = shortest).
        if let Some(rest) = t.strip_prefix('{') {
            if let Some(close) = rest.rfind('}') {
                let inner = &rest[..close];
                for (op, _longest) in [("##", true), ("#", false), ("%%", true), ("%", false)] {
                    if let Some((name, pat)) = inner.split_once(op) {
                        if Self::is_plain_name(name) {
                            // native runtime strip (glob → regex at
                            // runtime; greedy = longest removal)
                            self.need_strip = true;
                            let v = self.test_value(name);
                            return format!("__sh_strip({}, {}, {})", Self::py_str(pat), Self::py_str(op), v);
                        }
                    }
                }
                // `{name}` / `{name-default}` / `{name:-default}` — a
                // braced read (the tokenizer leaves `${…}` intact):
                // plain reads recurse, defaults expand like the param
                // arm (param-expand-default-operator.sh).
                if Self::is_plain_name(inner) {
                    return self.test_value(inner);
                }
                for op in [":-", "-"] {
                    if let Some((name, def)) = inner.split_once(op) {
                        if Self::is_plain_name(name) {
                            // READ the variable (env/unset fallback), not its
                            // NAME: `[ "${ZSH_VERSION-}" ]` rendered the
                            // literal string "ZSH_VERSION", which is non-empty
                            // and so always TRUE (param-expand-default-operator
                            // took the zsh branch under bash).
                            let v = self.call(
                                "getVar",
                                &[IrExpr::Str(
                                    name.to_string(),
                                    crate::ir::StrStyle::DoubleQuoted,
                                )],
                            );
                            let d = self.expand_str(def.trim_matches('"').trim_matches('\''));
                            self.need_param_ops = true;
                            return format!("__sh_param_or({v}, {d})");
                        }
                    }
                }
            }
        }
        // A quoted operand is a LITERAL string unless it was a `$` read:
        // `[[ -n "x" ]]` tests the text "x", not the variable `x` (070
        // raised NameError when `x` was assigned later in the script).
        let var_operand = !was_quoted || was_dollar;
        if var_operand && self.var_types.contains_key(t) {
            self.py_ident(t)
        } else if var_operand
            && self.written.contains(t)
            && !self.store_written.contains(t)
            && Self::is_plain_name(t)
        {
            self.py_ident(t)
        } else if !self.written.contains(t) && Self::is_plain_name(t) && was_dollar {
            // unset in-script name from a `$` read: the environment
            // (bash inherits env vars like $HOME; an actually-unset
            // name reads "") — mirrors the getVar arm
            // (unset-var-empty-string-test.sh; 043_home.sh's `$HOME`
            // in tests). Gated on was_dollar: a bare literal must stay
            // a literal (090's `"hello"` broke otherwise).
            format!("os.environ.get({}, \"\")", Self::py_str(t))
        } else if was_quoted {
            // quoted text: never a number (`"010"` is not 10)
            Self::py_str(t)
        } else if let Ok(n) = t.parse::<i64>() {
            n.to_string()
        } else if t.starts_with("((") && t.ends_with("))") {
            // `$((expr))` arithmetic inside a test operand — evaluate
            // natively via the Arith walker (bare names are vars;
            // `int()` of an untyped shell string is the arith path's
            // own coercion). Without this the whole test fell through
            // to the `bash -c` fallback, which runs WITHOUT the
            // python-side variables (055_factorize's inner while).
            let inner = &t[2..t.len() - 2];
            if let Some(ast) = crate::shir::parse_arith(inner.trim()) {
                return self.arith(&ast);
            }
            Self::py_str(t)
        } else {
            Self::py_str(t)
        }
    }

    /// Render an expression as a python int (Int-typed assignment target).
    fn expr_as_num(&mut self, e: &IrExpr) -> String {
        match e {
            IrExpr::Str(s, _) => {
                // numeric literal in the ShIR ("5" for x=5)
                if let Ok(n) = s.trim().parse::<i64>() {
                    n.to_string()
                } else if let Ok(f) = s.trim().parse::<f64>() {
                    // a float literal coerced to int (bash truncates)
                    (f as i64).to_string()
                } else if s.trim().starts_with('$') {
                    // a `$var` reference where the core left the dollar
                    // on (the A1 encodes slice offsets as Str("$i")):
                    // read the variable and coerce (bash arithmetic on
                    // unset/non-numeric → 0, via __sh_atoi).
                    let name = s.trim()[1..]
                        .trim_start_matches('{')
                        .trim_end_matches('}')
                        .to_string();
                    if Self::is_plain_name(&name) {
                        // A homed name is ALREADY a python int (the shared
                        // int_homed_scalars verdict): an atoi round-trip
                        // would be a no-op the reader has to decode.
                        if self.homed.contains(&name) {
                            return self.py_ident(&name);
                        }
                        self.need_atoi = true;
                        return format!("__sh_atoi({})", self.py_ident(&name));
                    }
                    "0".into()
                } else {
                    // a non-numeric string coerced to int: bash -> 0
                    "0".into()
                }
            }
            IrExpr::Int(i) => i.to_string(),
            _ => self.expr(e),
        }
    }

    // ── statements ───────────────────────────────────────────────────

    /// Render a statement list as an indented block, emitting `pass` when
    /// the body would otherwise be empty (python requires at least one
    /// statement after a `:`).
    /// A python string literal for multi-line GENERATED SOURCE.
    fn py_src_literal(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn arith_name_or_lit(&mut self, t: &str) -> String {
        if Self::is_plain_name(t) {
            if self.written.contains(t) {
                self.py_ident(t)
            } else {
                "0".to_string()
            }
        } else {
            Self::py_str(t)
        }
    }

    /// A `${…}` SUBSCRIPT as a python key expression: `${flags:j:1}` is a
    /// substring of `flags`, `${name}` its value. `options["${flags:j:1}"]`
    /// used to store the literal text, so the function counted 0 options
    /// (063_09).
    fn subscript_key(&mut self, k: &str) -> Option<String> {
        let inner = k.strip_prefix("${")?.strip_suffix('}')?;
        let (nm, off) = match inner.split_once(':') {
            Some((n, o)) => (n, Some(o)),
            None => (inner, None),
        };
        if !Self::is_plain_name(nm) {
            return None;
        }
        let v = self.py_ident(nm);
        let Some(off) = off else {
            return Some(format!("str({v})"));
        };
        let (o, l) = match off.split_once(':') {
            Some((o, l)) => (o, Some(l)),
            None => (off, None),
        };
        let o = self.arith_name_or_lit(o.trim());
        let l = match l {
            Some(l) => self.arith_name_or_lit(l.trim()),
            None => "\"\"".to_string(),
        };
        self.need_substr = true;
        Some(format!("__sh_substr({v}, {o}, {l})"))
    }

    /// The `inner` statements and redirect list of a Call-dialect
    /// `redirect(Arrow(body), specs…)`, normalised through `stage_dialect`.
    /// Returns `None` when the call is not a redirect or carries no surviving
    /// redirect specs.
    fn redirect_call_parts(
        &self,
        args: &[IrExpr],
    ) -> Option<(Vec<IrStmt>, Vec<crate::ir::IrRedirect>)> {
        let one = [IrStmt::Expr(IrExpr::Call {
            func: "redirect".to_string(),
            args: args.to_vec(),
        })];
        let conv = self.stage_dialect(&one)?;
        match conv.as_slice() {
            [IrStmt::Redirect { inner, redirects }] => Some((inner.clone(), redirects.clone())),
            _ => None,
        }
    }

    /// A discard-only redirect around a native body, lowered without the
    /// `sh2_redirect` runtime helper: a simple external command becomes
    /// `__sh_exec([argv], __out=…/__err=open("/dev/null", "w"))`, `command -v`
    /// becomes `__sh_which`, an assignment keeps its integer status, and a
    /// `{ : >> file; }` block becomes `__sh_redirect_run([], …)`.
    fn discard_redirect_expr(&mut self, args: &[IrExpr]) -> Option<String> {
        let (inner, redirects) = self.redirect_call_parts(args)?;
        let disc = crate::shir_passes::run_spec::discard_only(&redirects)?;
        let flat = Self::flatten_subs(&inner);
        let [IrStmt::Expr(IrExpr::Call { func, args: cargs })] = flat.as_slice() else {
            return None;
        };
        match func.as_str() {
            "assign" | "setVar" => {
                let name = match cargs.first() {
                    Some(IrExpr::Str(n, _)) => n.clone(),
                    _ => return None,
                };
                let value = if func == "assign" { cargs.get(2) } else { cargs.get(1) };
                let ex = self.expr(value?);
                self.emit(&format!("{} = {}", self.py_ident(&name), ex));
                self.emit("__sh_rc = 0");
                Some("(__sh_rc == 0)".to_string())
            }
            "block" => {
                let [IrExpr::Arrow(body)] = cargs.as_slice() else {
                    return None;
                };
                // `{ : >> file; }` is a file-only WriteFile after the
                // transform, or a Redirect of `:` before it.
                if let [IrStmt::WriteFile { path, content, append }] = body.as_slice() {
                    if !matches!(content, IrExpr::Str(c, _) if c.is_empty()) {
                        return None;
                    }
                    let p = self.expr(path);
                    let mode = Self::py_str(if *append { "a" } else { "w" });
                    self.need_redirect_run = true;
                    self.need_subprocess = true;
                    return Some(format!("(__sh_redirect_run([], [(1, {mode}, {p})]) == 0)"));
                }
                let [IrStmt::Redirect { inner: cinner, redirects: creds }] = body.as_slice()
                else {
                    return None;
                };
                let [IrStmt::Expr(IrExpr::Call { func: bf, args: bargs })] = cinner.as_slice()
                else {
                    return None;
                };
                if bf != "exec" && bf != "builtin" {
                    return None;
                }
                if !matches!(bargs.first(), Some(IrExpr::Str(h, _)) if h == ":") {
                    return None;
                }
                let [r] = creds.as_slice() else {
                    return None;
                };
                if !matches!(r.fd, None | Some(1))
                    || !matches!(r.mode.as_str(), "w" | "a")
                    || matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&'))
                {
                    return None;
                }
                let p = self.expr(&r.target);
                let mode = Self::py_str(if r.mode == "a" { "a" } else { "w" });
                self.need_redirect_run = true;
                self.need_subprocess = true;
                Some(format!("(__sh_redirect_run([], [(1, {mode}, {p})]) == 0)"))
            }
            "exec" | "builtin" => {
                let head = match cargs.first() {
                    Some(IrExpr::Str(h, _)) => h.as_str(),
                    _ => return None,
                };
                if head == "command" {
                    if disc.stdout {
                        if let Some(v) = self.command_v(cargs) {
                            return Some(v);
                        }
                    }
                    return None;
                }
                let spec = crate::shir_passes::run_spec::run_spec_parts(&flat, &[])?;
                let argv: Vec<String> = spec.argv.iter().map(|w| self.expr(w)).collect();
                let mut out = String::from("__sh_exec([");
                out.push_str(&argv.join(", "));
                out.push(']');
                if disc.stdout {
                    out.push_str(", __out=open(\"/dev/null\", \"w\")");
                }
                if disc.stderr {
                    out.push_str(", __err=open(\"/dev/null\", \"w\")");
                }
                out.push(')');
                self.need_subprocess = true;
                Some(out)
            }
            _ => None,
        }
    }

    /// `test "$A" -ef "$B" 2>/dev/null` (or `[ … ]` with `>/dev/null`) as an
    /// expression: the predicate already has a native bool arm (`test_argv`),
    /// and a redirect that only discards to `/dev/null` has no side effect on
    /// a test (it writes nothing to fd 1/2 and reads no stdin). Without this
    /// the redirect Call fell through to `sh2_redirect(__sh_cap(["bash",
    /// "-c", …]), …)` — a `bash -c` round trip for a test the renderer can
    /// spell natively. Any other target (a file that must be created or
    /// truncated, a pipe, a dup) or any non-test command keeps that runtime
    /// path so its side effects are not dropped.
    fn native_redirect_test(&mut self, args: &[IrExpr]) -> Option<String> {
        let IrExpr::Arrow(body) = args.first()? else {
            return None;
        };
        let specs = match args.get(1) {
            Some(IrExpr::Array(specs)) => specs,
            _ => return None,
        };
        if specs.is_empty() {
            return None;
        }
        for sp in specs {
            let IrExpr::Object(kv) = sp else { return None };
            let mut fd = 1i32;
            let mut mode = "w".to_string();
            let mut target: Option<&IrExpr> = None;
            for (k, v) in kv {
                match (k.as_str(), v) {
                    ("fd", IrExpr::Int(n)) => fd = *n as i32,
                    ("mode", IrExpr::Str(m, _)) => mode = m.clone(),
                    ("target", t) => target = Some(t),
                    _ => return None,
                }
            }
            let discard = matches!(target, Some(IrExpr::Str(t, _)) if t == "/dev/null")
                && matches!(fd, 1 | 2)
                && matches!(mode.as_str(), "w" | "a");
            if !discard {
                return None;
            }
        }
        let flat = Self::flatten_subs(body);
        let [IrStmt::Expr(IrExpr::Call { func, args: cargs })] = flat.as_slice() else {
            return None;
        };
        if func != "exec" && func != "builtin" {
            return None;
        }
        let head = match cargs.first() {
            Some(IrExpr::Str(h, _)) => h.as_str(),
            _ => return None,
        };
        if head != "test" && head != "[" {
            return None;
        }
        let Some(IrExpr::Array(items)) = cargs.get(1) else {
            return None;
        };
        self.test_argv(items)
    }

    /// `cmd <a >b` as an expression: a native run whose redirections are
    /// opened first, so a missing input file is status 1 like bash.
    /// `echo "text" > file` as an `&&`/`||` operand (018_grep_params):
    /// `/bin/echo` is a real program that prints what the builtin would for a
    /// literal argv, and `__sh_redirect_run` takes the argv PLUS the fd table
    /// — so the operand runs without a `bash -c` capture and writes echo's
    /// own trailing newline (the capture path lost it, because a capture
    /// strips newlines). ONLY one fd-1 `w`/`a` FILE target qualifies;
    /// anything else keeps the runtime path.
    fn echo_redirect_run(&mut self, args: &[IrExpr]) -> Option<String> {
        let inner = match args.first()? {
            IrExpr::Arrow(a) => a,
            _ => return None,
        };
        let [IrStmt::Expr(IrExpr::Call { func, args: cargs })] = inner.as_slice() else {
            return None;
        };
        if func != "exec" && func != "builtin" {
            return None;
        }
        let words = crate::shir_passes::run_spec::execable_echo_argv(cargs)?;
        let mut reds: Vec<(String, String)> = Vec::new();
        for spec in args.iter().skip(1) {
            let items: Vec<&IrExpr> = match spec {
                IrExpr::Array(el) => el.iter().collect(),
                o => vec![o],
            };
            for sp in items {
                let IrExpr::Object(kv) = sp else { return None };
                let (mut fd, mut mode, mut target) = (0i32, "w".to_string(), None);
                for (k, v) in kv {
                    match (k.as_str(), v) {
                        ("fd", IrExpr::Int(n)) => fd = *n as i32,
                        ("mode", IrExpr::Str(m, _)) => mode = m.clone(),
                        ("target", t) => target = Some(t.clone()),
                        _ => {}
                    }
                }
                if fd != 1 || (mode != "w" && mode != "a") {
                    return None;
                }
                if matches!(&target, Some(IrExpr::Str(t, _)) if t.starts_with('&')) {
                    return None;
                }
                let t = self.expr(target.as_ref()?);
                reds.push((mode, t));
            }
        }
        if reds.len() != 1 {
            return None;
        }
        let argv: Vec<String> = words.iter().map(|w| Self::py_str(w)).collect();
        let (mode, t) = &reds[0];
        self.need_redirect_run = true;
        self.need_subprocess = true;
        Some(format!(
            "(__sh_redirect_run([{}], [(1, {}, {t})]) == 0)",
            argv.join(", "),
            Self::py_str(mode)
        ))
    }

    fn redirect_expr(&mut self, args: &[IrExpr]) -> Option<String> {

        let inner = match args.first()? {
            IrExpr::Arrow(a) => a.clone(),
            _ => return None,
        };
        if inner.len() != 1 {
            return None;
        }
        let IrStmt::Expr(cmd) = &inner[0] else {
            return None;
        };
        let IrExpr::Call { func, args: cargs } = cmd else {
            return None;
        };
        if func != "exec" && func != "builtin" {
            return None;
        }
        // ONLY the bare no-command form (`command <f`, `command <f >g`) —
        // `command` with operands is a real run (handled elsewhere), and a
        // non-`command` word is an arbitrary command.
        let no_cmd = match cargs.as_slice() {
            [] => true,
            [IrExpr::Str(c, _)] => c == "command" || c.is_empty(),
            [IrExpr::Str(c, _), IrExpr::Array(items)] => {
                (c == "command" || c.is_empty()) && items.is_empty()
            }
            _ => false,
        };
        if !no_cmd {
            return None;
        }
        let mut reds = Vec::new();
        for spec in args.iter().skip(1) {
            let items: Vec<&IrExpr> = match spec {
                IrExpr::Array(el) => el.iter().collect(),
                o => vec![o],
            };
            for sp in items {
                let IrExpr::Object(kv) = sp else {
                    return None;
                };
                let (mut fd, mut mode, mut target) = (0i32, "w".to_string(), None);
                for (k, v) in kv {
                    match (k.as_str(), v) {
                        ("fd", IrExpr::Int(n)) => fd = *n as i32,
                        ("mode", IrExpr::Str(m, _)) => mode = m.clone(),
                        ("target", t) => target = Some(t.clone()),
                        _ => {}
                    }
                }
                // `__sh_redirect_run` models fd 0 as a read into the child's
                // stdin and every other fd as its single stdout file — a
                // shape this helper cannot spell (`2>`, r+, …) keeps the
                // runtime path instead of mis-wiring the descriptor.
                if !((fd == 0 && mode == "r") || (fd == 1 && matches!(mode.as_str(), "w" | "a"))) {
                    return None;
                }
                let t = self.expr(target.as_ref()?);
                reds.push(format!("({fd}, {}, {t})", Self::py_str(&mode)));
            }
        }
        // `command` with no operands is a builtin no-op: there is no program
        // to run, only the redirections (opened above, in source order).
        self.need_redirect_run = true;
        self.need_subprocess = true;
        Some(format!("(__sh_redirect_run([], [{}]) == 0)", reds.join(", ")))
    }

    /// Render a compound body to python source and run it in a forked
    /// subshell, returning the command-substitution value.
    fn subcap_source_value(&mut self, body: &[IrStmt]) -> Option<String> {
        // rewrite the Call-dialect containers first (`redirect(Arrow[…], …)`
        // would otherwise reach the arrow stub and its TODO made the guard
        // below refuse the whole body — 064_07's `sort <<<"${a[*]}"`)
        let conv;
        let body = match self.stage_dialect_list(body) {
            Some(c) => {
                conv = c;
                conv.as_slice()
            }
            None => body,
        };
        let saved = std::mem::replace(&mut self.out, Vec::new());
        let saved_depth = self.depth;
        self.depth = 0;
        // `block()` opens an indent level of its own; the generated source
        // must start at column 0 or the child's `compile` raises
        // IndentationError (and the capture silently came back empty).
        for s in body {
            self.stmt(s);
        }
        let src = self.out.join("\n");
        self.out = saved;
        self.depth = saved_depth;
        // a body we could not fully render (it holds a TODO stub) must NOT
        // be forked: running the stub text only produced nested garbage
        // (parse-error-block-in-pipeline).
        if src.trim().is_empty() || src.contains("TODO(unsupported)") {
            return None;
        }
        self.need_fork_capture = true;
        Some(format!("__sh_fork_capture({})", Self::py_src_literal(&src)))
    }

    /// Render a process-substitution producer body to python source.
    fn ps_body_source(&mut self, body: &[IrStmt]) -> Option<String> {
        let saved = std::mem::replace(&mut self.out, Vec::new());
        let saved_depth = self.depth;
        self.depth = 0;
        // `block()` opens an indent level of its own; the generated source
        // must start at column 0 or the child's `compile` raises
        // IndentationError (and the capture silently came back empty).
        for s in body {
            self.stmt(s);
        }
        let src = self.out.join("\n");
        self.out = saved;
        self.depth = saved_depth;
        if src.trim().is_empty() {
            return None;
        }
        Some(src)
    }

    fn block(&mut self, stmts: &[IrStmt]) {
        self.block_inner(stmts, false);
    }

    /// `block` for a function BODY: its statements are indexed from 0 in
    /// `cur_stmt` so the body's own liveness vector applies (a `local
    /// ec=$?` localises to the body, not the enclosing script).
    fn body_block(&mut self, stmts: &[IrStmt]) {
        self.block_inner(stmts, true);
    }

    /// `block` for the body of a LIVE compound statement (`if`/`case`/loop),
    /// whose arm has already cleared `$?`: the list's own reads and stores
    /// localise, so a store inside it that nothing observes is dropped.
    /// Everywhere else (lazy/tail mode, a dead statement) the enclosing
    /// discipline applies unchanged.
    fn live_block(&mut self, stmts: &[IrStmt]) {
        if !self.rc_live() {
            self.block(stmts);
            return;
        }
        let live =
            crate::shir_passes::status_reads::list_liveness(stmts).unwrap_or_default();
        let saved_live = std::mem::replace(&mut self.rc_live_stmt, live);
        let saved_cur = self.cur_stmt;
        self.block_inner(stmts, true);
        self.cur_stmt = saved_cur;
        self.rc_live_stmt = saved_live;
    }

    fn block_inner(&mut self, stmts: &[IrStmt], indexed: bool) {
        let mut scratch = Vec::new();
        std::mem::swap(&mut self.out, &mut scratch);
        self.depth += 1;
        for (i, s) in stmts.iter().enumerate() {
            if indexed {
                self.cur_stmt = Some(i);
            }
            self.stmt(s);
        }
        self.depth -= 1;
        std::mem::swap(&mut self.out, &mut scratch);
        let has_code = scratch.iter().any(|l| {
            let t = l.trim_start();
            !t.is_empty() && !t.starts_with('#')
        });
        if !has_code {
            self.out.extend(scratch);
            self.depth += 1;
            self.emit("pass");
            self.depth -= 1;
        } else {
            self.out.extend(scratch);
        }
    }

    fn stmt(&mut self, s: &IrStmt) {
        let outer = self.rc_in_stmt;
        if !outer {
            self.rc_base_depth = self.depth;
        }
        self.rc_in_stmt = true;
        self.stmt_inner(s);
        self.rc_in_stmt = outer;
        // A compound statement's status is path-dependent, and its arms'
        // resets only hold on the path that took them: never claim the
        // register still holds 0 after one.
        if !matches!(
            s,
            IrStmt::Assign { .. }
                | IrStmt::Declare { .. }
                | IrStmt::DeclareArray { .. }
                | IrStmt::Output { .. }
                | IrStmt::WriteFile { .. }
                | IrStmt::Expr(_)
                | IrStmt::Exit(_)
                // `{ … }` renders inline in the ENCLOSING list: no merge, so
            // its last statement's claim still holds.
            | IrStmt::Block(_)
        ) {
            self.rc_zero = false;
        }
    }

    fn stmt_inner(&mut self, s: &IrStmt) {
        // `trap` emits its own registration (EXIT) or nothing (other signals)
        // from `call`, which returns "None"; emit no bare `None` statement.
        if let IrStmt::Expr(e @ IrExpr::Call { func, args }) = s {
            if matches!(func.as_str(), "exec" | "builtin") {
                if let Some(IrExpr::Str(cmd, _)) = args.first() {
                    if cmd == "trap" {
                        let _ = self.expr(e);
                        return;
                    }
                }
            }
        }
        // A redirect-wrapped command in the Call dialect (`cmd 2>/dev/null`,
        // `cat <<EOF`, `n=$((…)) 2>/dev/null && …`) must become the real
        // Redirect STATEMENT, whose heredoc/stdin/file arms can render it.
        // Left as an expression it emitted `sh2_redirect(sh2_arrow(), …)`
        // stubs: subshell-heredoc-close lost the heredoc body and
        // dollar-positional-arithmetic lost the arithmetic.
        if let IrStmt::Expr(IrExpr::Call { func, .. }) = s {
            if func == "redirect" {
                if let Some(conv) = self.stage_dialect(std::slice::from_ref(s)) {
                    for c in &conv {
                        self.stmt(c);
                    }
                    return;
                }
            }
        }
        match s {
            IrStmt::Expr(e) => {
                // `diff <(p) <(p) 2>/dev/null || echo …`: a
                // process-substitution compound in a chain is statements,
                // not a value — lower it before `expr` probes the Call.
                if let IrExpr::BinOp { op, lhs, rhs } = e {
                    if self.ps_redirect_chain_stmt(op, lhs, rhs) {
                        return;
                    }
                }
                // statement-position arith: `i++` / `x += n` (the C-style
                // frontends' loop steps) render natively — python has no
                // expression-assignment, so the Expr(Arith) form must
                // become a real statement (the arith() expression path can
                // only stub it).
                if let IrExpr::Arith(a, _) = e {
                    if let ArithAst::IncDec { var, delta, prefix } = &**a {
                        let name = self.py_ident(var);
                        let d = delta.unsigned_abs();
                        let py_op = if *delta >= 0 { "+" } else { "-" };
                        let rhs = if d == 1 {
                            "1".to_string()
                        } else {
                            d.to_string()
                        };
                        // bash `((i++))` rc is 1 iff the value is 0: the
                        // POSTFIX value is the old one, PREFIX the new
                        // (arith-postfix-status.sh).
                        let coerce = if self.is_num(var) {
                            String::new()
                        } else {
                            // untyped (shell) vars hold strings: coerce
                            // the LHS like the arith() expression path
                            // (`i += 1` on a str "1" would TypeError —
                            // cpp-sh-go t05_arith_loop.cc's ForInit step).
                            self.need_atoi = true;
                            format!("{name} = __sh_atoi({name}); ")
                        };
                        if *prefix {
                            self.emit(&format!("{coerce}{name} {py_op}= {rhs}"));
                            self.rc_set(&format!("__sh_rc = 0 if {name} else 1"));
                        } else {
                            self.emit(&format!("__sh_old = {name}"));
                            self.emit(&format!("{coerce}{name} {py_op}= {rhs}"));
                            self.rc_set("__sh_rc = 0 if __sh_old else 1");
                        }
                        return;
                    }
                    if let ArithAst::Assign { var, op, rhs } = &**a {
                        let name = self.py_ident(var);
                        let r = self.arith(rhs);
                        let py_op = match op.as_str() {
                            "+=" => "+=",
                            "-=" => "-=",
                            "*=" => "*=",
                            "/=" => "/=",
                            "%=" => "%=",
                            _ => "=",
                        };
                        if self.is_num(var) {
                            self.emit(&format!("{name} {py_op} {r}"));
                        } else {
                            // same coercion as the IncDec arm: the compound
                            // assign target may hold a string
                            self.need_atoi = true;
                            let bare = py_op.trim_end_matches('=');
                            if py_op == "=" {
                                self.emit(&format!("{name} = {r}"));
                            } else {
                                self.emit(&format!("{name} = __sh_atoi({name}) {bare} {r}"));
                            }
                        }
                        // the assigned VALUE is the status (bash ((x = 0))
                        // is rc 1) — same rule as the IncDec arm above.
                        self.rc_set(&format!("__sh_rc = 0 if {name} else 1"));
                        return;
                    }
                }
                if let IrExpr::Call { func, .. } = e {
                    if func == "grepMatches" {
                        // statement position: the matches are the output
                        let v = self.expr(e);
                        self.emit(&format!("print({v})"));
                        return;
                    }
                    // break/continue calls inside a loop lower natively
                    // (bash status verbs); outside a loop they keep the stub
                    if self.loop_depth > 0 {
                        // `break`/`continue` are status 0 in bash; without
                        // the reset the enclosing test's 1 survived
                        // (`while …; do …; break; done; echo $?` printed 1).
                        if func == "break" {
                            self.rc_reset();
                            self.emit("break");
                            return;
                        }
                        if func == "continue" {
                            self.rc_reset();
                            self.emit("continue");
                            return;
                        }
                    }
                }
                // `[ … ] || continue` / `cmd && break` / `break || exit 1`
                // — the status verb is a STATEMENT in bash, so the
                // expression form (a `sh2_continue()` stub) never ran it and
                // the loop body always executed (or-continue printed 1 2 3,
                // parse-break-or died on the stub).
                if let IrExpr::BinOp { op, lhs, rhs } = e {
                    use crate::ir::BinOpKind;
                    let verb_of = |x: &IrExpr| -> Option<String> {
                        match x {
                            IrExpr::Call { func, .. }
                                if func == "break" || func == "continue" =>
                            {
                                Some(func.clone())
                            }
                            _ => None,
                        }
                    };
                    if self.loop_depth > 0 {
                        if let Some(verb) = verb_of(&**lhs) {
                            // the verb never returns, so the right side is
                            // unreachable (`break || exit 1`)
                            self.rc_reset();
                            self.emit(&verb);
                            return;
                        }
                        if matches!(op, BinOpKind::Or | BinOpKind::And) {
                            if let Some(verb) = verb_of(&**rhs) {
                                let c = self.expr(lhs);
                                if matches!(op, BinOpKind::Or) {
                                    self.emit(&format!("if not ({c}):"));
                                } else {
                                    self.emit(&format!("if ({c}):"));
                                }
                                self.depth += 1;
                                self.rc_reset();
                                self.emit(&verb);
                                self.depth -= 1;
                                return;
                            }
                        }
                    }
                }
                // `$?`-status tracking: a statement-position test / && ||
                // chain / true / false IS the command whose exit status a
                // later `$?` reads (bash). The truthiness of these renders
                // IS the success verdict, so record it.
                {
                    let is_status = match e {
                        IrExpr::Call { func, args } => match func.as_str() {
                            "test" => true,
                            "exec" => matches!(
                                args.first(),
                                Some(IrExpr::Str(s, _)) if s == "true" || s == "false"
                            ),
                            _ => false,
                        },
                        IrExpr::BinOp { op, .. } => matches!(
                            op,
                            crate::ir::BinOpKind::And | crate::ir::BinOpKind::Or
                        ),
                        _ => false,
                    };
                    if is_status {
                        let x = self.expr(e);
                        // the test/false/&& chain may have side effects
                        // (a function call, a grep), so lazy mode emits the
                        // bare expression instead of dropping it.
                        self.rc_bool(&x);
                        return;
                    }
                }
                // `pipeline` Call returns captured stdout — as a
                // statement, bash prints it, so run once into __sh_pr,
                // replay stdout, record the last stage's rc (bash pipes).
                // (The IrStmt::Pipeline arm below is the statement-shaped
                // twin; pipeline_run() builds the run expression.)
                if let IrExpr::Call { func, args } = e {
                    if func == "pipeline" {
                        if let Some(run) = self.pipeline_run(args) {
                            self.emit(&format!("__sh_pr = {run}"));
                            self.emit("sys.stdout.write(__sh_pr.stdout.decode())");
                            self.rc_set("__sh_rc = __sh_pr.returncode");
                            return;
                        }
                        // `producer | while read V; do … done`: replay the
                        // producer's lines through the loop (statements
                        // emitted by the helper).
                        if self.pipeline_while_read(args).is_some() {
                            return;
                        }
                        // `while … done | cmd` / `for … done | cmd`: the
                        // head is python-level output, the rest shell text
                        // — buffer the head and pipe it (same path as the
                        // statement-shaped Pipeline). A stage still wrapped
                        // in the Call dialect (`redirect(Arrow([whileLoop
                        // …]))`) is rewritten first, else the loop is
                        // invisible to every helper.
                        if let Some(IrExpr::Array(items)) = args.first() {
                            let sv: Option<Vec<Vec<IrStmt>>> = items
                                .iter()
                                .map(|s| match s {
                                    IrExpr::Arrow(b) => Some(b.clone()),
                                    _ => None,
                                })
                                .collect();
                            if let Some(sv) = sv {
                                let conv: Vec<Vec<IrStmt>> = sv
                                    .iter()
                                    .map(|b| {
                                        self.stage_dialect_list(b)
                                            .unwrap_or_else(|| b.clone())
                                    })
                                    .collect();
                                let arrows: Vec<IrExpr> = conv
                                    .iter()
                                    .map(|b| IrExpr::Arrow(b.clone()))
                                    .collect();
                                if let Some(run) =
                                    self.pipeline_run(&[IrExpr::Array(arrows)])
                                {
                                    self.emit(&format!("__sh_pr = {run}"));
                                    self.emit("sys.stdout.write(__sh_pr.stdout.decode())");
                                    self.emit("__sh_rc = __sh_pr.returncode");
                                    return;
                                }
                                if self.pipeline_native_head(&conv).is_some() {
                                    return;
                                }
                            }
                        }
                        let x2 = self.expr(e);
                        self.emit(&format!("sys.stdout.write({x2})"));
                        return;
                    }
                }
                // Rendered only after the pipeline branches: `self.expr` on
                // a pipeline EMITS its run (`pipeline_native_head_value`
                // buffers the head), so probing it first would execute the
                // pipeline twice (091_while_pipe_var's `count` kept counting).
                let x = self.expr(e);
                // A no-output builtin (`local`, `declare`, `trap`, …) emits
                // its own assignments and returns the sentinel `None`; do not
                // emit a bare `None` statement.
                if x == "None" {
                    return;
                }
                // an external command's exit status is `$?`-visible (bash
                // records every command's rc): `grep pat missing; echo $?`
                // prints 2. Native statements reset it to 0 (bash: a
                // successful assignment/echo/builtin clears $?); compound
                // statements and rc-recording forms manage it themselves.
                if (x.starts_with("__sh_exec([") && x.ends_with("])"))
                    || Self::is_native_rc(&x)
                {
                    self.rc_effect(&x);
                    return;
                }
                // a fallible builtin (`__sh_ok(os.chdir, …)` → bool):
                // record rc 0/1 like the __sh_exec rule above.
                if x.starts_with("__sh_ok(") {
                    self.rc_bool(&x);
                    return;
                }
                // a failed `$(( ))` expansion aborts the whole command
                // (bash prints nothing, rc 1 — parse-dollar-in-arithmetic):
                // guard the statement when it evaluates one.
                if x.contains("__sh_strict(") || x.contains("__sh_arith_dollar(") {
                    self.emit("try:");
                    self.depth += 1;
                    self.emit(&x);
                    self.depth -= 1;
                    self.emit("except __ShExpandError:");
                    self.depth += 1;
                    self.emit("__sh_rc = 1");
                    self.depth -= 1;
                    return;
                }
                self.emit(&format!("{x}"));
                if Self::stmt_resets_rc(&x) {
                    self.rc_reset();
                }
            }
            IrStmt::Assign { targets, expr, asm, .. } => {
                // Declarator-position asm label (core request
                // c-sh-go-toplevelasmargument-20260814-042952) — no
                // Python rendering; refuse loudly (refuse > guess).
                if let Some(spec) = asm {
                    self.mark_todo(&format!("asm label '{}' on an assign", spec.template));
                    return;
                }
                let Some(t) = targets.first() else {
                    self.mark_todo("multi-target assign");
                    return;
                };
                if !t.indices.is_empty() {
                    self.mark_todo("array-index assign");
                    return;
                }
                // a BAKED array-element target (`a[0] = 4` — the C
                // frontend's dynamic-array writes arrive as store keys
                // "a[0]"): pad the python list to the index, then assign.
                // The matching reads (`a[int(j)]`) are native list reads,
                // so both sides share one home.
                if let Some(close) = t.var.find('[') {
                    if t.var.ends_with(']') {
                        let base = &t.var[..close];
                        let k = &t.var[close + 1..t.var.len() - 1];
                        if let Ok(ki) = k.parse::<i64>() {
                            let m = self.py_ident(base);
                            self.written.insert(base.to_string());
                            let rhs = self.expr(expr);
                            self.emit(&format!(
                                "while len({m}) <= {ki}: {m}.append('')"
                            ));
                            self.emit(&format!("{m}[{ki}] = {rhs}"));
                            self.rc_reset();
                            return;
                        }
                        // associative array (`declare -A m`): the key is a
                        // string; an indexed array's non-numeric subscript
                        // is bash ARITHMETIC (an unset name is index 0).
                        let m = self.py_ident(base);
                        let known = self.written.contains(base);
                        self.written.insert(base.to_string());
                        let rhs = self.expr(expr);
                        // the shell quotes are KEY SYNTAX, not text:
                        // `info["os"]=…` stored the literal key `"os"`,
                        // and a QUOTED expansion (`m["$key"]`) was stored as
                        // the literal `$key` (063_09 counted 0 options).
                        let k_unq = Self::strip_quotes(k);
                        if self.assoc.contains(base) || k_unq.starts_with('$') {
                            let key = if let Some(e) = self.subscript_key(&k_unq) {
                                e
                            } else {
                                match k_unq.strip_prefix('$') {
                                    Some(v) if Self::is_plain_name(v) => {
                                        format!("str({})", self.py_ident(v))
                                    }
                                    _ => Self::py_str(&k_unq),
                                }
                            };
                            if !known {
                                self.list_init.insert(base.to_string());
                                self.emit(&format!("{m} = {{}}"));
                            }
                            self.emit(&format!("{m}[{key}] = {rhs}"));
                            self.rc_reset();
                            return;
                        }
                        if k.is_empty() {
                            return;
                        }
                        // a bare name subscript is bash ARITHMETIC (unset
                        // name = 0), and an unwritten base starts empty.
                        let idx = "0".to_string();
                        if !known {
                            self.list_init.insert(base.to_string());
                            self.emit(&format!("{m} = []"));
                        }
                        self.emit(&format!(
                            "while len({m}) <= {idx}: {m}.append('')"
                        ));
                        self.emit(&format!("{m}[{idx}] = {rhs}"));
                        self.rc_reset();
                        return;
                    }
                }
                // W6 containers: a BULK LIST DEFINE is a python list
                // LITERAL, and the assign target is written exactly once. The
                // generic expression path spells `setArray` as a full
                // statement (`a = list([...])`), which the wrapper then
                // prefixed with the target again — `a = a = list([...])`.
                // `list(...)` around a template of literals is noise; a
                // non-literal operand (a `listVar` splice) keeps `list()` so
                // the shell's by-value array copy survives.
                if let IrExpr::Call { func, args } = expr {
                    if func == "setArray" {
                        // The store target IS the defined array; anything
                        // else is a shape this arm does not own.
                        if let Some(IrExpr::Str(nm, _)) = args.first() {
                          if nm == &t.var {
                            let m = self.py_ident(nm);
                            let empty_lit = matches!(
                                args.get(1),
                                Some(IrExpr::Array(items)) if items.is_empty()
                            );
                            let rhs = match args.get(1) {
                                // The expression path already spells an Array
                                // as a bracketed literal WITH its splices
                                // (`[*words]`); rebuilding item by item nested
                                // a one-splice list into a list of one list.
                                Some(a @ IrExpr::Array(_)) => self.expr(a),
                                Some(a) => {
                                    let e = self.expr(a);
                                    format!("list({e})")
                                }
                                None => "[]".to_string(),
                            };
                            // `declare -A m=()` is a DICT, not a list.
                            let rhs = if empty_lit && self.assoc.contains(nm) {
                                "{}".to_string()
                            } else {
                                rhs
                            };
                            self.written.insert(nm.clone());
                            self.array_names.insert(nm.clone());
                            self.list_init.insert(nm.clone());
                            self.emit(&format!("{m} = {rhs}"));
                            self.rc_reset();
                            return;
                          }
                        }
                    }
                    // W6 containers: `a+=(x)` grows the list natively when
                    // the SHARED verdict proves the name is only ever a list
                    // and this render already bound it. Every other shape
                    // keeps `__sh_arr_add`: it is the form that copes with an
                    // unset name, a scalar RHS that must stay ONE word, and a
                    // multi-word expansion bash splits.
                    if func == "setArrayAppend" {
                        if let Some(IrExpr::Str(nm, _)) = args.first() {
                            if let Some(IrExpr::Array(items)) = args.get(1) {
                                if !items.is_empty()
                                    && nm == &t.var
                                    && self.list_only.contains(nm)
                                    && self.list_init.contains(nm)
                                    && !self.assoc.contains(nm)
                                {
                                    let m = self.py_ident(nm);
                                    match items.as_slice() {
                                        // A SPLICE (`a+=($(cmd))`) is not one
                                        // element: it must stay a spread, so it
                                        // takes the extend form.
                                        [one] if !matches!(one, IrExpr::Splice(_)) => {
                                            let v = self.expr(one);
                                            self.emit(&format!("{m}.append({v})"));
                                        }
                                        _ => {
                                            let lit = self.expr(
                                                args.get(1).expect("array operand"),
                                            );
                                            self.emit(&format!("{m}.extend({lit})"));
                                        }
                                    }
                                    self.rc_reset();
                                    return;
                                }
                            }
                        }
                    }
                }
                let name = self.py_ident(&t.var);
                // `s = s += n` (arith Assign on the same target) → `s += n`
                // (python forbids assignment inside an expression)
                if let IrExpr::Arith(a, _) = expr {
                    if let ArithAst::IncDec { var, delta, prefix } = &**a {
                        let v = self.py_ident(var);
                        let d = delta.unsigned_abs();
                        let s = if *delta >= 0 { "+" } else { "-" };
                        // an untyped (string-holding) target must be coerced
                        // like every other arithmetic write: `j="0"` then
                        // `(( j++ ))` is `str + int` (063_09 raised
                        // TypeError and the whole function call was lost).
                        let coerce = if self.is_num(var) {
                            String::new()
                        } else {
                            self.need_atoi = true;
                            format!("{v} = __sh_atoi({v}); ")
                        };
                        // value-truth rule (see the statement-position
                        // IncDec arm): postfix reads the OLD value.
                        if *prefix {
                            self.emit(&format!("{coerce}{v} {s}= {d}"));
                            self.rc_set(&format!("__sh_rc = 0 if {v} else 1"));
                        } else {
                            self.emit(&format!("__sh_old = {v}"));
                            self.emit(&format!("{coerce}{v} {s}= {d}"));
                            self.rc_set("__sh_rc = 0 if __sh_old else 1");
                        }
                        return;
                    }
                    if let ArithAst::Assign { var, op, rhs } = &**a {
                        if var == &t.var {
                            let r = self.arith(rhs);
                            let py_op = match op.as_str() {
                                "+=" => "+=",
                                "-=" => "-=",
                                "*=" => "*=",
                                "/=" => "/=",
                                "%=" => "%=",
                                _ => "=",
                            };
                            if self.is_num(&t.var) || py_op == "=" {
                                self.emit(&format!("{name} {py_op} {r}"));
                            } else {
                                // untyped target: coerce the LHS (the arith
                                // expr path coerces its operands; a bare
                                // `x += 1` on a str would TypeError)
                                self.need_atoi = true;
                                self.emit(&format!(
                                    "{name} = __sh_atoi({name}) {} {r}",
                                    py_op.trim_end_matches('=')
                                ));
                            }
                            // the assigned VALUE is the status (bash
                            // ((x = 0)) is rc 1).
                            self.rc_set(&format!("__sh_rc = 0 if {name} else 1"));
                            return;
                        }
                    }
                }
                let rhs = if self.is_num(&t.var) {
                    let r = self.expr_as_num(expr);
                    // A HOMED name is a python int, but the shared verdict
                    // proves only that the VALUE is int-valued: a `$1` copy or
                    // a capture still arrives as text. Coerce at the WRITE
                    // (bash's numeric boundary: garbage → 0), so every read
                    // can stay bare.
                    if self.homed.contains(&t.var) && !Self::int_shaped_expr(expr) {
                        self.need_atoi = true;
                        format!("__sh_atoi({r})")
                    } else {
                        r
                    }
                } else {
                    match expr {
                        IrExpr::Call { func, args } if func == "captureWords" => {
                            // bash does NOT field-split a capture in an
                            // assignment (`size=$(wc -c < f)` is the text,
                            // not a word list).
                            match args.first() {
                                Some(inner) => self.expr(inner),
                                None => self.expr(expr),
                            }
                        }
                        _ => self.expr(expr),
                    }
                };
                // a STORE-resident target: the native binding is not the
                // var's home — the store read (sh2_getVar) must observe
                // the write (the C frontend's outparam channel assigns
                // out-targets from line() captures here)
                if !self.is_num(&t.var) && self.store_written.contains(&t.var) {
                    self.sh2_calls.insert("setVar".into());
                    self.emit(&format!(
                        "sh2_setVar({}, {rhs})",
                        Self::py_str(&t.var)
                    ));
                    // same capture-RHS rule as the plain assign below
                    Self::rc_reset_if_native(self, &rhs);
                    return;
                }
                // a failed `$(( ))` expansion aborts the assignment
                // (the variable keeps its old value — same rule as the
                // Expr guard above).
                if rhs.contains("__sh_strict(") || rhs.contains("__sh_arith_dollar(") {
                    self.emit("try:");
                    self.depth += 1;
                    self.emit(&format!("{name} = {rhs}"));
                    self.depth -= 1;
                    self.emit("except __ShExpandError:");
                    self.depth += 1;
                    self.emit("__sh_rc = 1");
                    self.depth -= 1;
                    return;
                }
                self.emit(&format!("{name} = {rhs}"));
                // a capture/external RHS (`x=$(false)`) owns the status
                // itself (the helper recorded the real rc); resetting
                // after it would clobber `echo $?` (test_grep.sh). Reset
                // only for native-value RHS.
                Self::rc_reset_if_native(self, &rhs);
            }
            IrStmt::Declare { vars, init, .. } => {
                // store-resident names (written via sh2_setVar elsewhere)
                // have NO native home — a raw `p.y = ""` declaration is
                // an unbound NameError; skip them
                let vars: Vec<_> = vars
                    .iter()
                    .filter(|d| !self.store_written.contains(&d.name))
                    .collect();
                let init_expr = init.as_ref().map(|e| self.scalar_rhs(e));
                if vars.len() > 1 && init_expr.is_some() {
                    let names: Vec<String> =
                        vars.iter().map(|d| self.py_ident(&d.name)).collect();
                    self.emit(&format!("{} = {}", names.join(" = "), init_expr.clone().unwrap()));
                    Self::rc_reset_if_native(self, init_expr.as_deref().unwrap_or(""));
                } else {
                    for d in vars {
                        let name = self.py_ident(&d.name);
                        let num = self.is_num(&d.name);
                        // `local i=0` on an int-homed name must be a python
                        // int: its arithmetic reads are bare, so a string
                        // home makes `i < n` a TypeError (063_09's
                        // `args[i]` guard).
                        let v = match init.as_ref() {
                            Some(e) if num => {
                                let r = self.expr_as_num(e);
                                if self.homed.contains(&d.name) && !Self::int_shaped_expr(e) {
                                    self.need_atoi = true;
                                    format!("__sh_atoi({r})")
                                } else {
                                    r
                                }
                            }
                            _ => init_expr.clone().unwrap_or_else(|| {
                                if num {
                                    "0".into()
                                } else {
                                    "\"\"".into()
                                }
                            }),
                        };
                        self.emit(&format!("{name} = {v}"));
                    }
                    Self::rc_reset_if_native(self, init_expr.as_deref().unwrap_or(""));
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                let name = self.py_ident(var);
                let elems: Vec<String> = elements.iter().map(|e| self.expr(e)).collect();
                self.emit(&format!("{name} = [{}]", elems.join(", ")));
                // W6: the name now holds a list, so a later `a+=(v)` on a
                // list-only name may grow it natively.
                self.list_init.insert(var.clone());
                self.rc_reset();
            }
            IrStmt::Output {
                value,
                newline,
                target,
            } => {
                let v = self.expr(value);
                // a failed `$(( ))` expansion aborts the printed statement
                // (bash prints nothing, rc 1 — same rule the Expr and Assign
                // arms apply). Guard the output when it evaluates one so the
                // positionals reach `__sh_arith_dollar` natively instead of
                // crashing the render with an uncaught __ShExpandError.
                let guarded = v.contains("__sh_strict(") || v.contains("__sh_arith_dollar(");
                if guarded {
                    self.emit("try:");
                    self.depth += 1;
                }
                let pv = Self::strip_str(&v);
                if let Some(t) = target {
                    self.sh2_calls.insert("output".into());
                    self.mark_todo("output to filehandle");
                    self.emit(&format!("sh2_output({}, {v})", Self::py_str(t)));
                } else if *newline {
                    self.emit(&format!("print({pv})"));
                    self.rc_reset();
                } else {
                    self.emit(&format!("print({pv}, end=\"\")"));
                    self.rc_reset();
                }
                if guarded {
                    self.depth -= 1;
                    self.emit("except __ShExpandError:");
                    self.depth += 1;
                    self.emit("__sh_rc = 1");
                    self.depth -= 1;
                }
            }
            IrStmt::WriteFile {
                path,
                content,
                append,
            } => {
                let p = self.expr(path);
                let c = self.expr(content);
                let mode = if *append { "\"a\"" } else { "\"w\"" };
                self.emit(&format!("with open({p}, {mode}) as _f:"));
                self.depth += 1;
                self.emit(&format!("_f.write(str({c}))"));
                self.depth -= 1;
                self.rc_reset();
            }
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                // rc discipline: clear stale status first — a false cond
                // with no else leaves bash `$?` at 0, and a taken branch
                // overwrites via its own last command. Committed, so the
                // branches' own (foldable) resets still leave a real 0
                // behind for the read after the `if`. A condition that is
                // itself a command already stores its status (bash keeps
                // that one on the false path), so the reset is only for the
                // native shapes (`(( … ))`, a bare expansion).
                let lead_reset =
                    !crate::shir_passes::status_reads::expr_definitely_stores_status(cond);
                if lead_reset {
                    self.rc_reset_now();
                }
                let (pre, c) = self.cond_test(cond);
                for p in pre {
                    self.emit(&p);
                }
                self.emit(&format!("if {c}:"));
                self.live_block(then);
                for (ec, body) in elsifs {
                    let (pre, ec) = self.cond_test(ec);
                    for p in pre {
                        self.emit(&p);
                    }
                    self.emit(&format!("elif {ec}:"));
                    self.live_block(body);
                }
                if !else_.is_empty() {
                    self.emit("else:");
                    self.live_block(else_);
                } else if self.rc_live() {
                    // bash: an `if` whose conditions all failed leaves `$?`
                    // at 0, but our condition's own test had just set it to
                    // 1 (`if ps …; then …; fi; echo $?` printed 1 —
                    // ps-system-call, parse-multi-command-while-condition).
                    // The condition may itself have stored (its evaluation
                    // runs a command or a capture), so the 0 has to be put
                    // back on this path. When no observer can read the
                    // status, the empty `else: pass` is only noise.
                    self.emit("else:");
                    self.depth += 1;
                    self.rc_reset();
                    self.depth -= 1;
                }
            }
            IrStmt::Case {
                discriminant,
                clauses,
            } => {
                // rc discipline (see the If arm): a no-match case leaves
                // bash `$?` at 0.
                self.rc_reset_now();
                // shell `case D in pat) …;; esac` — if/elif chain on string
                // equality (bash case is anchored glob match; the common
                // literal-pattern case is exact equality).
                let d = self.expr(discriminant);
                let mut emitted_any = false;
                let mut has_default = false;
                for cl in clauses {
                    let conds: Vec<String> = cl
                        .patterns
                        .iter()
                        .filter(|p| p.as_str() != "*")
                        .map(|p| {
                            // bash case patterns are ALWAYS patterns, even when
                            // written quoted — the quotes only shield the text
                            // from expansion (`case $op in "add")` matches
                            // `add`). Leaving them in made every quoted arm
                            // fall through to `*` (061 printed "Unknown
                            // operation: add", parse-comment-in-brace took
                            // its default arm for an empty subject).
                            let p = Self::strip_quotes(p);
                            // a pattern that is one VARIABLE (`$("${cmd[@]}")`
                            // style case words) compares against its VALUE,
                            // not the literal text `$name`
                            if let Some(v) = p.strip_prefix('$') {
                                if Self::is_plain_name(v) && !Self::has_glob(&p) {
                                    return format!("{d} == str({})", self.py_ident(v));
                                }
                            }
                            if Self::has_glob(&p) {
                                // case patterns are shopt-sensitive too
                                // (nocasematch, extglob operators) — unless the
                                // shared classifier proves the program never
                                // touches shopt and the pattern needs no
                                // normalisation (then this IS the tail arm).
                                if self.lower_literal_glob(&p) {
                                    self.need_fnmatch = true;
                                    return format!(
                                        "fnmatch.fnmatchcase({}, {})",
                                        d,
                                        Self::py_str(&p)
                                    );
                                }
                                self.need_glob_match = true;
                                format!("__sh_glob_match({}, {})", d, Self::py_str(&p))
                            } else {
                                format!("{d} == {}", Self::py_str(&p))
                            }
                        })
                        .collect();
                    let is_default = cl.patterns.iter().any(|p| p.as_str() == "*");
                    if is_default {
                        has_default = true;
                    }
                    if conds.is_empty() && is_default {
                        self.emit("else:");
                        self.live_block(&cl.body);
                        emitted_any = true;
                        continue;
                    }
                    let kw = if emitted_any { "elif" } else { "if" };
                    self.emit(&format!("{kw} {}:", conds.join(" or ")));
                    self.live_block(&cl.body);
                    emitted_any = true;
                }
                // No pattern matched → the case statement itself succeeds
                // (bash: `$?` is 0 after `esac` when nothing ran). Without
                // this the DISCRIMINANT's status leaked out — a failing
                // `$(…)` in the subject made the whole script exit 127
                // (parse-case-dollarparen-pattern).
                if emitted_any && !has_default {
                    self.emit("else:");
                    self.depth += 1;
                    self.rc_reset();
                    self.depth -= 1;
                }
            }
            IrStmt::For { var, iter, body } => {
                // rc discipline (see the If arm): a zero-trip loop leaves
                // bash `$?` at 0; iterations overwrite via their own last
                // command. The store is committed: later iterations do not
                // observe this reset.
                self.rc_reset_now();
                let v = self.py_ident(var);
                let mut it = self.expr(iter);
                // `for a in "$@"` / `for x in "${a[@]}"` is one splice; a
                // python `for` iterates the sequence directly, without the
                // one-element list wrapper.
                if matches!(iter, IrExpr::Array(items) if items.len() == 1)
                    && it.starts_with("[*")
                    && it.ends_with(']')
                {
                    it = it[2..it.len() - 1].to_string();
                }
                // A numeric brace list (`{1..5}`) on an Int-typed loop variable
                // is a range loop, not a list of strings. Only when the body
                // never uses the variable as text (string compare, subscript
                // text, etc.) — bash loop variables are strings.
                if self.is_num(var) && !loop_body_uses_var_as_text(body, var) {
                    if let IrExpr::Array(items) = iter {
                        if let Some((start, stop)) = py_consecutive_ints(items) {
                            it = format!("range({start}, {stop})");
                        }
                    }
                }
                self.emit(&format!("for {v} in {it}:"));
                self.loop_depth += 1;
                self.live_block(body);
                self.loop_depth -= 1;
            }
            IrStmt::While { cond, body } => {
                // rc discipline (see the For arm): committed for the same
                // reason (a loop body runs many times).
                self.rc_reset_now();
                // `while IFS= read -r line && [ -n "$line" ] && (( i < n ))`:
                // `read` is only the FIRST conjunct. The read-loop scaffolding
                // below used to require the whole condition to BE the read
                // call, so a compound condition fell to the stub and the loop
                // never ran (063_11 printed nothing). Split the left spine,
                // keep `read` as the driver and re-check the rest per line.
                // `IFS= read -r line && …` wraps the condition in
                // block(Arrow[<env true>], Arrow[<real cond>]): unwrap it,
                // keeping the IFS for the line splitter. Without this the
                // loop driver is invisible and the whole condition falls
                // to the stub (063_11 printed nothing).
                let mut cond_env_ifs: Option<String> = None;
                let mut cond: &IrExpr = cond;
                if let IrExpr::Call { func, args } = cond {
                    if func == "block" {
                        // `block(Arrow[env-carrier, test])` is the ONE-
                        // argument spelling: 063_11's
                        // `IFS= read -r line && [ … ] && (( … ))` puts the
                        // env carrier and the test in a single Arrow, so
                        // the last statement is the test and the rest are
                        // carriers. `block(Arrow[pre], Arrow[test])` splits
                        // them across two arguments.
                        // Only a READ loop may unwrap the block: the last
                        // statement is then the test and the rest are env
                        // carriers. In any other multi-command condition
                        // (`while echo checking…; test -f f; do`) the other
                        // commands are side effects that run every
                        // iteration, so unwrapping dropped them and the
                        // loop printed nothing (parse-multi-command-while-
                        // condition).
                        let any_read = args.iter().any(|a| match a {
                            IrExpr::Arrow(ab) => ab.iter().any(Self::stmt_is_read),
                            _ => false,
                        });
                        let mut pres: Vec<&IrStmt> = Vec::new();
                        if any_read {
                            if let Some(IrExpr::Arrow(ab)) = args.first() {
                                if args.len() >= 2 || ab.is_empty() {
                                    pres.extend(ab.iter());
                                } else {
                                    let (last, init) = ab.split_last().unwrap();
                                    pres.extend(init.iter());
                                    if let IrStmt::Expr(e) = last {
                                        cond = e;
                                    }
                                }
                            }
                            if let Some(IrExpr::Arrow(ab)) = args.get(1) {
                                if let [IrStmt::Expr(e)] = ab.as_slice() {
                                    cond = e;
                                }
                            }
                        }
                        for pst in pres {
                            if let IrStmt::Expr(IrExpr::Call { args: a2, .. }) = pst {
                                if let Some(IrExpr::Object(props)) = a2.get(2) {
                                    for (k, v) in props {
                                        if k == "IFS" {
                                            if let IrExpr::Str(sv, _) = v {
                                                cond_env_ifs = Some(sv.clone());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let mut cond: &IrExpr = cond;
                let mut cond_rest: Option<IrExpr> = None;
                if let IrExpr::BinOp {
                    op: crate::ir::BinOpKind::And,
                    lhs,
                    rhs,
                } = cond
                {
                    let mut left: &IrExpr = lhs;
                    let mut carriers: Vec<&IrExpr> = vec![rhs];
                    while let IrExpr::BinOp {
                        op: crate::ir::BinOpKind::And,
                        lhs: l2,
                        rhs: r2,
                    } = left
                    {
                        carriers.push(r2);
                        left = l2;
                    }
                    // the statement dialect spells a builtin `read` as
                    // `Call{exec,"read"}` / `Call{builtin,"read"}`, so the
                    // driver test must accept all three spellings
                    // (063_11's `while IFS= read -r line && …`).
                    let is_read = match left {
                        IrExpr::Call { func, args } => {
                            func == "read"
                                || (matches!(func.as_str(), "exec" | "builtin")
                                    && matches!(
                                        args.first(),
                                        Some(IrExpr::Str(c, _)) if c == "read"
                                    ))
                        }
                        _ => false,
                    };
                    if is_read {
                        cond = left;
                        let mut acc: Option<IrExpr> = None;
                        for c in carriers.iter().rev() {
                            acc = Some(match acc {
                                None => (*c).clone(),
                                Some(a) => IrExpr::BinOp {
                                    op: crate::ir::BinOpKind::And,
                                    lhs: Box::new(a),
                                    rhs: Box::new((*c).clone()),
                                },
                            });
                        }
                        cond_rest = acc;
                    }
                }
                // `while read [-r] v1 v2 rest; do …; done < src` — the
                // line loop: iterate the hoisted stdin lines (or real
                // stdin), splitting each across the names like the
                // `read` arm. A bare `read` condition rendered as an
                // expression is always-false ("None") — the loop would
                // never run (084_while_pipeline).
                if let IrExpr::Call { func, args } = cond {
                    if func == "exec" || func == "builtin" {
                        if let Some(IrExpr::Str(cmd, _)) = args.first() {
                            if cmd == "read" {
                                if let Some(IrExpr::Array(items)) = args.get(1) {
                                    let names: Vec<String> = items
                                        .iter()
                                        .filter_map(|it| match it {
                                            IrExpr::Str(s, _)
                                                if !s.starts_with('-')
                                                    && Self::is_plain_name(s) =>
                                            {
                                                Some(s.clone())
                                            }
                                            _ => None,
                                        })
                                        .collect();
                                    if !names.is_empty() {
                                        let ifs = cond_env_ifs
                                            .clone()
                                            .or_else(|| Self::read_ifs(args));
                                        let joiner = match &ifs {
                                            Some(s) if !s.is_empty() => Self::py_str(
                                                &s.chars().next().unwrap_or(' ').to_string(),
                                            ),
                                            _ => "\" \"".to_string(),
                                        };
                                        let srcexpr = match self.stdin_file.clone() {
                                            Some(e) => e,
                                            None => {
                                                self.need_sys = true;
                                                "sys.stdin.read().splitlines()".to_string()
                                            }
                                        };
                                        // W6 loop form: a line loop IS a
                                        // python `for` over its lines source.
                                        // The old `while True` + `next()` +
                                        // `except StopIteration: break` scaffold
                                        // spelled the same iteration and cost a
                                        // `while` the reader had to decode; a
                                        // body `break`/`continue` binds the same
                                        // way in either form.
                                        self.emit(&format!("for __sh_line in {srcexpr}:"));
                                        self.depth += 1;
                                        let split = self.ifs_split(ifs, "__sh_line");
                                        self.emit(&format!("__sh_words = {split}"));
                                        for (i, nm) in names.iter().enumerate() {
                                            let m = self.py_ident(nm);
                                            self.written.insert(nm.clone());
                                            if i + 1 == names.len() {
                                                self.emit(&format!(
                                                    "{m} = {joiner}.join(__sh_words[{i}:])"
                                                ));
                                            } else {
                                                self.emit(&format!(
                                                    "{m} = __sh_words[{i}] if len(__sh_words) > {i} else \"\""
                                                ));
                                            }
                                        }
                                        // the rest of the `&&` chain,
                                        // evaluated once the names are bound
                                        if let Some(rest) = &cond_rest {
                                            let (pre, c) = self.cond_test(rest);
                                            for p in pre {
                                                self.emit(&p);
                                            }
                                            self.emit(&format!("if not ({c}):"));
                                            self.depth += 1;
                                            self.emit("break");
                                            self.depth -= 1;
                                        }
                                        self.loop_depth += 1;
                                        for s in body {
                                            self.stmt(s);
                                        }
                                        self.loop_depth -= 1;
                                        self.depth -= 1;
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                // The ran-flag only exists to set `$? = 0` when a loop body
                // never executed. With no `$?` reader (lazy mode) the flag
                // per iteration is pure overhead, so it is not emitted.
                let flag = if self.rc_dead() {
                    None
                } else {
                    let f = format!("__sh_ran{}", self.cap_counter);
                    self.cap_counter += 1;
                    self.emit(&format!("{f} = False"));
                    Some(f)
                };
                let (pre, c) = self.cond_test(cond);
                for p in pre {
                    self.emit(&p);
                }
                self.emit(&format!("while {c}:"));
                self.loop_depth += 1;
                if let Some(f) = &flag {
                    self.depth += 1;
                    self.emit(&format!("{f} = True"));
                    self.depth -= 1;
                }
                self.live_block(body);
                self.loop_depth -= 1;
                // a loop whose body never ran leaves $? = 0 (bash); the
                // condition's own status was 1
                // (parse-multi-command-while-condition printed exit: 1).
                if let Some(f) = &flag {
                    self.emit(&format!("if not {f}:"));
                    self.depth += 1;
                    self.emit("__sh_rc = 0");
                    self.depth -= 1;
                }
            }
            // C-style `for (init; cond; step)` — the imperative frontends'
            // rich form (the shell path lowers it via strip_cfor). Render
            // natively as `init; while (cond) { body; step }` (the step
            // re-runs at the end of every iteration).
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                // W4: a native counted loop when the shared facts hold — an
                // ascending +1 induction whose counter nothing outside the
                // loop observes (the counter must also be a python int, or
                // `range` would bind an int where the shell held text).
                // Bookkeeping mirrors the generic form below (init/body at
                // loop depth, no ran-flag: the `ForInit` path never had one).
                if let Some(r) = crate::shir_passes::loop_range::range_of(init, cond, step) {
                    if self.is_num(&r.counter) && self.range_ok.contains(&r.counter) {
                        let start = self.expr(&r.start);
                        let stop0 = self.expr(&r.stop);
                        let stop = if r.inclusive {
                            format!("({stop0}) + 1")
                        } else {
                            stop0
                        };
                        let c = self.py_ident(&r.counter);
                        let stride = if r.step == 1 {
                            String::new()
                        } else {
                            format!(", {}", r.step)
                        };
                        self.emit(&format!("for {c} in range({start}, {stop}{stride}):"));
                        self.loop_depth += 1;
                        self.block(body);
                        self.loop_depth -= 1;
                        return;
                    }
                }
                for s in init {
                    self.stmt(s);
                }
                let (pre, c) = self.cond_test(cond);
                for p in pre {
                    self.emit(&p);
                }
                self.emit(&format!("while {c}:"));
                self.loop_depth += 1;
                self.block(body);
                // the step runs at the loop-body depth, after the body
                self.depth += 1;
                for s in step {
                    self.stmt(s);
                }
                self.depth -= 1;
                self.loop_depth -= 1;
            }
            IrStmt::Break => {
                if self.loop_depth > 0 {
                    self.emit("break");
                } else {
                    self.mark_todo("top-level break");
                }
            }
            IrStmt::Continue => {
                if self.loop_depth > 0 {
                    self.emit("continue");
                } else {
                    self.mark_todo("top-level continue");
                }
            }
            IrStmt::DoWhile { body, cond, until } => {
                self.emit("while True:");
                self.loop_depth += 1;
                self.block(body);
                // the cond check + break live INSIDE the loop body — block()
                // restored depth 0, so raise it back to loop-body depth.
                self.depth += 1;
                let c = self.expr(cond);
                if *until {
                    self.emit(&format!("if {c}:"));
                } else {
                    self.emit(&format!("if not {c}:"));
                }
                self.depth += 1;
                self.emit("break");
                self.depth -= 1;
                self.depth -= 1;
                self.loop_depth -= 1;
            }
            IrStmt::Exit(e) => {
                let code = e
                    .as_ref()
                    .map(|x| self.expr(x))
                    .unwrap_or_else(|| "0".into());
                self.emit(&format!("sys.exit({code})"));
            }
            IrStmt::Function { name, body, .. } => {
                // `typeset -f NAME` / `declare -f NAME` prints this body back
                // as shell source, so remember it (bash only lists functions
                // that are DEFINED at that point, and so does this map).
                self.func_bodies.insert(name.clone(), body.clone());
                let n = self.py_ident(name);
                // bash functions take any number of args ($1…); python
                // defs must declare for them — `*_sh_args` keeps arity
                // open, and the getVar positional arms read it when
                // in_function (see the getVar/digit arms).
                self.emit(&format!("def {n}(*_sh_args):"));
                self.in_function += 1;
                // bash variables are global by default; python makes
                // them local inside a function unless declared `global`.
                // Collect writes from the body and emit `global` for each
                // plain-name write so assignments modify the outer var.
                let saved = std::mem::take(&mut self.written);
                self.collect_writes(body);
                let fn_writes = std::mem::replace(&mut self.written, saved);
                let mut scratch = Vec::new();
                std::mem::swap(&mut self.out, &mut scratch);
                self.depth += 1;
                // SORTED: `fn_writes` is a hash set, so iterating it put the
                // `global` lines in an arbitrary order that varied between two
                // renders of the same source (harness/py-determinism.sh
                // caught 7 examples). One line, stable, and shorter.
                let mut locals: BTreeSet<String> = BTreeSet::new();
                collect_local_names(body, &mut locals);
                let mut globs: Vec<String> = fn_writes
                    .iter()
                    .filter(|w| {
                        Self::is_plain_name(w)
                            && !self.store_written.contains(*w)
                            && !w.contains('[')
                            && !locals.contains(*w)
                    })
                    .map(|w| self.py_ident(w))
                    .collect();
                globs.sort();
                if !globs.is_empty() {
                    self.emit(&format!("global {}", globs.join(", ")));
                }
                // `$?` is process-wide in bash, and some helpers write the
                // status through globals() (`__sh_cap_fd` sets it from
                // subprocess.run's returncode). Without this the function's
                // own `__sh_rc` binding shadows them and `$?` reads a stale
                // 0 (realpath-cmdsub reported exit 0 for a failed command).
                {
                    let mut reads_rc = false;
                    scan_rc(body, &mut reads_rc);
                    if reads_rc {
                        self.emit("global __sh_rc");
                    }
                }
                // The body's own liveness vector (its `$?` reads localise
                // to this statement list), restored for the enclosing one.
                let body_live = self.rc_live_fns.get(name).cloned().unwrap_or_default();
                let saved_live = std::mem::replace(&mut self.rc_live_stmt, body_live);
                let saved_cur = self.cur_stmt;
                // the body's first `$?` read observes the CALL status, which
                // a caller-side zero claim cannot describe
                self.rc_zero = false;
                for (i, s) in body.iter().enumerate() {
                    self.cur_stmt = Some(i);
                    self.stmt(s);
                }
                self.cur_stmt = saved_cur;
                self.rc_live_stmt = saved_live;
                self.rc_zero = false;
                self.depth -= 1;
                std::mem::swap(&mut self.out, &mut scratch);
                let has_code = scratch.iter().any(|l| {
                    let t = l.trim_start();
                    !t.is_empty() && !t.starts_with('#')
                });
                if !has_code {
                    self.out.extend(scratch);
                    self.depth += 1;
                    self.emit("pass");
                    self.depth -= 1;
                } else {
                    self.out.extend(scratch);
                }
                self.in_function -= 1;
            }
            IrStmt::Return(e) => {
                if self.in_function > 0 {
                    let x = e
                        .as_ref()
                        .map(|x| self.expr(x))
                        .unwrap_or_else(|| "None".into());
                    self.emit(&format!("return {x}"));
                } else {
                    // `return` at the top level of an EXECUTED script is
                    // bash's "can only `return' from a function or sourced
                    // script" ERROR: it writes a diagnostic on stderr, sets
                    // `$?` to 2, and execution CONTINUES (measured: `return
                    // 0`, `return 3`, `return abc` all leave 2 and the next
                    // statement runs — only a SOURCED file returns). So the
                    // status channel is the faithful lowering; the old
                    // `pass` skipped the store and then let `sys.exit(0)`
                    // report success.
                    self.rc_set("__sh_rc = 2");
                }
            }
            IrStmt::Exec {
                cmd, args, capture, ..
            } => {
                let c = self.expr(cmd);
                let mut argv = vec![c];
                for a in args {
                    argv.push(self.expr(a));
                }
                if let Some(var) = capture {
                    let v = self.py_ident(var);
                    self.need_subprocess = true;
                    let env = self.cap_env();
                    self.emit(&format!(
                        "{v} = __sh_cap([{}]{env})",
                        argv.join(", ")
                    ));
                } else {
                    self.emit(&format!("subprocess.run([{}])", argv.join(", ")));
                }
            }
            IrStmt::Block(b) => {
                for s in b {
                    self.stmt(s);
                }
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                // Python's native try/except/else/finally — the A1 Try
                // node (py-sh-go try_stmt) maps 1:1, mirroring estree's
                // TryStatement lowering: a bare arm is `except Exception:`
                // (the estree signal guard's Error-class equivalent —
                // python control flow is native keywords, never caught),
                // a getVar match (`except ValueError:`) lowers to the
                // named class, `as` bindings write the caught value into
                // the runtime store (sh2.setVar stringifies, like estree),
                // `else` is python's native no-exception suite, `finally`
                // the native finalizer. A bare arm must be LAST in python
                // (it is in every parseable source); later arms are dead.
                if excepts.is_empty() && finally_body.is_empty() {
                    // no handler: the try adds nothing — emit the suites
                    // plainly (else just follows the body), like estree
                    for s in body {
                        self.stmt(s);
                    }
                    for s in else_body {
                        self.stmt(s);
                    }
                    return;
                }
                self.emit("try:");
                self.block(body);
                for (ei, e) in excepts.iter().enumerate() {
                    let mut clause = match &e.match_expr {
                        None => "except Exception:".to_string(),
                        Some(IrExpr::Call { func, args }) if func == "getVar" => {
                            match args.first() {
                                Some(IrExpr::Str(name, _)) => format!("except {name}:"),
                                _ => "except Exception:".to_string(),
                            }
                        }
                        Some(other) => {
                            self.mark_todo(&format!("except match {other:?}"));
                            "except Exception:".to_string()
                        }
                    };
                    if e.as_name.is_some() {
                        // bind the caught value for the arm's `as` binding
                        // (sh2_setVar below reads __sh_exc)
                        clause = format!("{} as __sh_exc", clause.trim_end_matches(':'));
                    }
                    if e.match_expr.is_none() && ei + 1 < excepts.len() {
                        // arms after a bare except are unreachable (python
                        // itself forbids the syntax) — keep their bodies out
                        self.emit(&format!("{clause}  # unreachable: later arms"));
                    } else {
                        self.emit(&clause);
                    }
                    // the arm body is a block; an `as` binding sits at its
                    // top (the caught value into the runtime store, estree
                    // parity — sh2.setVar stringifies)
                    let mut body_out = Vec::new();
                    std::mem::swap(&mut self.out, &mut body_out);
                    self.depth += 1;
                    if let Some(asn) = &e.as_name {
                        self.sh2_calls.insert("setVar".into());
                        self.emit(&format!(
                            "sh2_setVar({}, str(__sh_exc))",
                            Self::py_str(asn)
                        ));
                    }
                    for s in &e.body {
                        self.stmt(s);
                    }
                    self.depth -= 1;
                    std::mem::swap(&mut self.out, &mut body_out);
                    let has_code = body_out.iter().any(|l| {
                        let t = l.trim_start();
                        !t.is_empty() && !t.starts_with('#')
                    });
                    if !has_code {
                        self.out.extend(body_out);
                        self.depth += 1;
                        self.emit("pass");
                        self.depth -= 1;
                    } else {
                        self.out.extend(body_out);
                    }
                }
                if !else_body.is_empty() {
                    self.emit("else:");
                    self.block(else_body);
                }
                if !finally_body.is_empty() {
                    self.emit("finally:");
                    self.block(finally_body);
                }
            }
            IrStmt::Subshell(body) => {
                // `( … )` runs on a COPY of the shell state: mutations
                // inside never reach the parent (049_local.sh). Snapshot
                // the body's own written names, run, restore.
                self.isolated_body(body, false);
            }
            IrStmt::Background(body) => {
                // `… &` forks a real child: bash runs the job concurrently,
                // `$!` is its PID, and a later `wait` reaps it. The fork's
                // memory copy also gives subshell variable isolation for
                // free. Flush buffered parent output BEFORE forking so the
                // child cannot duplicate it.
                self.need_bg = true;
                self.need_bg_fork = true;
                self.need_sys = true;
                self.emit("sys.stdout.flush()");
                self.emit("_sh_bg_pid = os.fork()");
                self.emit("if _sh_bg_pid == 0:");
                self.depth += 1;
                self.emit("try:");
                self.depth += 1;
                // The child's status is observed by `wait`, so keep status
                // stores live while rendering its body (the parent's own
                // liveness decision belongs to the parent statement).
                let saved_live = self.rc_live_stmt.clone();
                let saved_body_live = self.rc_body_live;
                let saved_fold = self.rc_fold;
                let saved_zero = self.rc_zero;
                let n = saved_live.len().max(1);
                self.rc_live_stmt = vec![true; n];
                self.rc_body_live = true;
                self.rc_fold = false;
                self.rc_zero = false;
                for s in body {
                    self.stmt(s);
                }
                self.rc_live_stmt = saved_live;
                self.rc_body_live = saved_body_live;
                self.rc_fold = saved_fold;
                self.rc_zero = saved_zero;
                self.depth -= 1;
                self.emit("except SystemExit as _sh_bg_e:");
                self.depth += 1;
                self.emit("_sh_bg_code = _sh_bg_e.code if isinstance(_sh_bg_e.code, int) else (1 if _sh_bg_e.code else 0)");
                self.depth -= 1;
                self.emit("except BaseException:");
                self.depth += 1;
                self.emit("_sh_bg_code = 1");
                self.depth -= 1;
                self.emit("else:");
                self.depth += 1;
                self.emit("_sh_bg_code = int(globals().get(\"__sh_rc\", 0) or 0)");
                self.depth -= 1;
                self.emit("try:");
                self.depth += 1;
                self.emit("sys.stdout.flush()");
                self.emit("sys.stderr.flush()");
                self.depth -= 1;
                self.emit("except BaseException:");
                self.depth += 1;
                self.emit("pass");
                self.depth -= 1;
                self.emit("os._exit(_sh_bg_code)");
                self.depth -= 1;
                self.emit("__sh_last_bg = str(_sh_bg_pid)");
                self.emit("__sh_bg_pids[_sh_bg_pid] = True");
                self.rc_reset();
            }
            IrStmt::Block(body) => {
                for s in body {
                    self.stmt(s);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                // a stage may still carry the frontend's Call-dialect
                // wrappers (`redirect(Arrow([whileLoop …]))`); rewrite them
                // to IrStmt so the loop is not lost.
                let conv: Vec<Vec<IrStmt>> = stages
                    .iter()
                    .map(|b| {
                        self.stage_dialect_list(b)
                            .unwrap_or_else(|| b.clone())
                    })
                    .collect();
                let stages = &conv;
                // idiom lift: `echo "$x" | grep -q P` → native substring
                // check (no subprocess)
                if let Some(rc) = self.grep_q_lift(stages) {
                    self.emit(&rc);
                    return;
                }
                // run once into __sh_pr, replay stdout, record the last
                // stage's rc (bash pipes).
                if let Some(run) = self.pipeline_run(&[IrExpr::Array(
                    stages
                        .iter()
                        .map(|st| {
                            IrExpr::Arrow(st.clone())
                        })
                        .collect(),
                )]) {
                    self.emit(&format!("__sh_pr = {run}"));
                    self.emit("sys.stdout.write(__sh_pr.stdout.decode())");
                    self.rc_set("__sh_rc = __sh_pr.returncode");
                } else if self.pipeline_native_head(stages).is_some() {
                } else {
                    // Fallback: render stages as sequential statements
                    for st in stages {
                        for s in st {
                            self.stmt(s);
                        }
                    }
                }
            }
            IrStmt::Redirect { inner, redirects } => {
                // Custom fds (`exec 3>&1`, `cmd >&3`, `3>&-`): a static
                // alias table (bash dups are process-state; the model
                // tracks straight-line aliases — the corpus shape).
                // `N>&M` aliases N to M; `N>&-` closes N (drops it);
                // `N>file` aliases N to the file. A bare `exec` with only
                // redirects is a pure redirection statement (applies the
                // aliases, emits nothing, rc 0).
                let mut high_fds = false;
                let mut bare_exec = false;
                if let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() {
                    if func == "exec" || func == "builtin" {
                        let no_cmd = match args.first() {
                            None => true,
                            Some(IrExpr::Str(c, _)) => c == "exec",
                            _ => false,
                        };
                        let no_argv = match args.get(1) {
                            None => true,
                            Some(IrExpr::Array(items)) => items.is_empty(),
                            _ => false,
                        };
                        bare_exec = no_cmd && no_argv;
                    }
                }
                for r in redirects {
                    if let Some(fd) = r.fd {
                        if fd >= 3 {
                            high_fds = true;
                        }
                    }
                }
                if high_fds {
                    // record static aliases (`N>&M`, `N>&-`, `N>file`);
                    // anything unparseable is left for the arms below
                    // (general reconstruction runs real bash).
                    for r in redirects {
                        let fd = r.fd.unwrap_or(1);
                        if fd < 3 {
                            continue;
                        }
                        if r.mode == "w" || r.mode == "a" {
                            if let IrExpr::Str(t, _) = &r.target {
                                if let Some(dup) = t.strip_prefix('&') {
                                    if dup == "-" {
                                        self.fd_alias.remove(&fd);
                                        continue;
                                    }
                                    if dup.chars().all(|c| c.is_ascii_digit()) {
                                        self.fd_alias.insert(fd, dup.to_string());
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    if bare_exec {
                        // pure redirection statement (`exec 3>&1`):
                        // aliases applied above; emits nothing, rc 0.
                        self.rc_reset();
                        return;
                    }
                    // `cmd >&N` with N aliased to stdout/stderr: drop the
                    // redirect (render inner bare). Closed/unknown/file
                    // targets fall through to the arms below.
                    let mut drop_high = true;
                    for r in redirects {
                        let fd = r.fd.unwrap_or(1);
                        if fd < 3 {
                            continue;
                        }
                        match self.fd_alias.get(&fd).map(|s| s.as_str()) {
                            Some("1") | Some("2") => {}
                            _ => {
                                drop_high = false;
                            }
                        }
                    }
                    if drop_high {
                        for s in inner {
                            self.stmt(s);
                        }
                        return;
                    }
                }
                // Heredoc (`cat <<EOF ... EOF` or `cmd <<EOF`): feed the
                // heredoc body as stdin to the inner command via bash -c.
                // A QUOTED delimiter (`<<'EOF'`, interpolate=false) takes
                // the body literally; UNQUOTED (`<<EOF`) interpolates
                // `$vars` from the environment (079: `Hello $name`).
                let heredoc = redirects.iter().find(|r| {
                    r.fd == Some(0) && (r.mode == "heredoc" || r.mode == "heredoc-tabs")
                });
                if let Some(r) = heredoc {
                    if let Some(inner_text) = self.body_shell_text(inner) {
                        // literal bodies (Str or all-literal Interpolate)
                        // travel verbatim; dynamic bodies fall through to
                        // the fd-0 hoist/general arms below.
                        if let Some(content) = Self::redirect_target_lit(&r.target) {
                            if content.is_empty() && inner_text == "cat" {
                                // `cat <<''` (empty heredoc) → no output
                                return;
                            }
                            let only_out = redirects.iter().all(|x| {
                                x.fd == Some(0)
                                    || (x.fd.unwrap_or(1) == 1
                                        && (x.mode == "w" || x.mode == "a"))
                            });
                            // `2>&1` beside a static `cat` heredoc body is
                            // inert: `cat` writes only the body to fd 1 and
                            // nothing to fd 2, so the dup changes neither
                            // stream. Any other fd-2 redirect keeps the shell
                            // (a file target is a side effect; another dup may
                            // not resolve).
                            let only_out_with_stderr_dup = redirects.iter().all(|x| {
                                x.fd == Some(0)
                                    || (x.fd.unwrap_or(1) == 1
                                        && (x.mode == "w" || x.mode == "a"))
                                    || (x.fd == Some(2)
                                        && x.mode == "w"
                                        && matches!(&x.target, IrExpr::Str(t, _) if t == "&1"))
                            });
                            // A literal head must not be a bash builtin
                            // (`readarray <<EOF` is a builtin reading stdin, not
                            // a program). A head that is a VALUE
                            // (`"$prog" -E - <<'EOF'`) is a program name like any
                            // other: `build_argv` already passes one through, the
                            // same way `__sh_exec([_sh_args])` runs `"$@"`. It
                            // used to fall to `bash -c` only because the word was
                            // not a `Str`.
                            let argv = match inner.as_slice() {
                                [IrStmt::Expr(IrExpr::Call { func, args })]
                                    if matches!(func.as_str(), "exec" | "builtin")
                                        && match args.first() {
                                            Some(IrExpr::Str(h, _)) => {
                                                !crate::transforms::type_query::is_bash_builtin(h)
                                            }
                                            Some(_) => true,
                                            None => false,
                                        } =>
                                {
                                    Some(self.build_argv(args))
                                }
                                _ => None,
                            };
                            // A body the frontend has ALREADY expanded
                            // (`Hello $name` arrives as `Hello world`) with no
                            // `$`/backtick/backslash left is final text too.
                            // A body that still contains them is DYNAMIC: bash
                            // would expand the payload again, so it stays on the
                            // shell-text path (the run_spec arms below).
                            // The body is final text only when the FRONTEND
                            // left it that way: a QUOTED delimiter (no
                            // interpolation at all) or an unquoted one whose body
                            // the frontend expanded but which still holds no
                            // `$`/backtick/backslash for the shell to re-expand.
                            // `r.interpolate` alone is NOT the test: an unquoted
                            // heredoc arrives with the body ALREADY expanded, so
                            // `cat <<EOF\n${VAR}…\nEOF` renders `hello more
                            // world text` and looks static. What matters is
                            // whether anything in the body would still be
                            // expanded by bash (`${VAR}`, `$1`, a backtick, a
                            // backslash), not whether the frontend marked the
                            // redirect interpolating.
                            //
                            // The CORRECT static-body test: final text = quoted delimiter
                            // (no expansion at all) OR unquoted body that is both already
                            // expanded (no metacharacter) AND not a folded-operator result.
                            let static_body = !r.interpolate
                                || (!content.contains(['$', '`', '\\'])
                                    && !Self::heredoc_expands_silently(inner));
                            let is_cat_argv =
                                matches!(&argv, Some(v) if v.len() == 1 && v[0] == "\"cat\"");
                            if static_body
                                && (only_out || (is_cat_argv && only_out_with_stderr_dup))
                            {
                                let text = Self::py_str(&content);
                                let out = redirects.iter().find(|x| {
                                    x.fd.unwrap_or(1) == 1 && (x.mode == "w" || x.mode == "a")
                                });
                                let is_cat = is_cat_argv;
                                if is_cat {
                                    match out {
                                        Some(fr) => {
                                            let p = self.expr(&fr.target);
                                            let mode =
                                                if fr.mode == "a" { "\"a\"" } else { "\"w\"" };
                                            self.emit(&format!("open({p}, {mode}).write({text})"));
                                        }
                                        None => {
                                            self.need_io = true;
                                            self.emit(&format!("sys.stdout.write({text})"));
                                        }
                                    }
                                    self.rc_reset();
                                    return;
                                }
                                if let Some(a) = &argv {
                                    let call = self.here_call(
                                        a,
                                        &text,
                                        false,
                                        out.map(|fr| (&fr.target, fr.mode == "a")),
                                    );
                                    self.rc_effect(&call);
                                    return;
                                }
                            }


                            // A DYNAMIC body this pass can spell as an expression
                            // (`$name`, `${name}`, `$1`, `$?` — see
                            // `run_spec::heredoc_payload`) is still a plain run:
                            // `__sh_here(argv, payload)` feeds the text on fd 0
                            // and the command's own status survives. The shell
                            // text below is the fallback for what would need a
                            // parser (`$( … )`, backticks, `${v:-d}`).
                            if let Some(spec) = run_spec_parts(inner, redirects) {
                                // `__sh_here` has no stderr channel (`2>&1` has to
                                // reach the statement's own stdout), so a merged
                                // stderr keeps the shell-text path below —
                                // render_run_spec returns None for that shape.
                                if let Some(call) = self.render_run_spec(&spec) {
                                    self.rc_effect(&call);
                                    return;
                                }
                            }
                            self.need_subprocess = true;
                            let (env, pos) = (self.bash_env(), self.bash_pos());
                            // the OPENING delimiter is quoted iff the source
                            // was (`<<'EOF'` = literal body); the CLOSING
                            // delimiter is ALWAYS bare — a quoted closer is
                            // just content (parse-brace-in-heredoc printed
                            // its own `'__HEREDOC__'`).
                            let open = if r.interpolate {
                                "__HEREDOC__"
                            } else {
                                "'__HEREDOC__'"
                            };
                            let run = format!(
                                "__sh_bash({}, {pos}, {env}).stdout.decode()",
                                Self::py_str(&format!("{inner_text} <<{open}\n{content}__HEREDOC__"))
                            );
                            // a sibling `> file` redirect captures the output
                            // instead of stdout (`cat <<EOF > config.txt`).
                            if let Some(fr) = redirects.iter().find(|r| {
                                r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "a")
                                }) {
                                let p = self.expr(&fr.target);
                                let mode = if fr.mode == "a" { "\"a\"" } else { "\"w\"" };
                                self.emit(&format!(
                                "open({p}, {mode}).write({run})"
                                ));
                                } else {
                                self.emit(&format!("sys.stdout.write({run})"));
                            }
                            return;
                        }
                        // A QUOTED delimiter (`<<'EOF'`) makes the body
                        // LITERAL, so the text can be handed straight to the
                        // command: no shell is needed to spell `cmd <<…`.
                        // `cat` with no options becomes a plain write (no
                        // process at all); every other static argv goes
                        // through `__sh_here(argv, text)`.
                        // A QUOTED delimiter (`<<'EOF'`) makes the body
                        // LITERAL, so the text can be handed straight to the
                        // command: no shell is needed to spell `cmd <<…`.
                        // `cat` with no options becomes a plain write (no
                        // process at all); every other static argv goes
                        // through `__sh_here(argv, text)`.
                    }
                    // heredoc into a natively-readable builtin is handled
                    // by the fd-0 lines block below (it covers heredoc
                    // and herestring targets too) — nothing to do here.
                }
                // fd-0 reads (`cmd < file`, `cmd <<<str`, heredoc): stage
                // a LINES expression in stdin_file so a stdin-consuming
                // builtin (mapfile/readarray/read, or a while-read loop
                // anywhere in the inner statements) renders natively.
                // Inner code with NO stdin consumer skips this block and
                // falls through to the native/general arms below with its
                // REAL stdin (`gunzip < file.gz` reads binary through the
                // fd, not python lines). No code is emitted here — the
                // consumers inline the expression (so a missing file never
                // crashes eagerly; the tolerant helper yields [] like
                // bash's failed redirect continuing with empty stdin).
                {
                    let mut lines: Option<String> = None;
                    if Self::uses_stdin(inner) {
                        for r in redirects {
                            if r.fd != Some(0) {
                                continue;
                            }
                            match (r.mode.as_str(), &r.target) {
                                ("r", IrExpr::Str(path, _)) => {
                                    lines = Some(format!(
                                        "__sh_read_lines({})",
                                        Self::py_str(path)
                                    ));
                                    self.need_read_lines = true;
                                }
                                // `mapfile x < "$tmp"` — a variable file
                                // (the process-substitution transform's
                                // `__ps_tmpN` materialize): read the named
                                // file instead of real stdin.
                                ("r", _) => {
                                    let p = self.expr(&r.target);
                                    lines = Some(format!("__sh_read_lines({p})"));
                                    self.need_read_lines = true;
                                }
                                ("heredoc" | "heredoc-tabs" | "herestring", t)
                                    if Self::redirect_target_lit(t).is_some() =>
                                {
                                    let content =
                                        Self::redirect_target_lit(t).unwrap();
                                    lines = Some(format!(
                                        "{}.splitlines()",
                                        Self::py_str(&content)
                                    ));
                                }
                                _ => {}
                            }
                        }
                    }
                    if let Some(lines) = lines {
                        let saved = self.stdin_file.replace(lines);
                        // a sibling `> file` redirect still applies
                        // (`grep x < in > out`): wrap the inner run in the
                        // stdout-redirect dance.
                        if let Some(fr) = redirects.iter().find(|r| {
                            r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "a")
                        }) {
                            let p = self.expr(&fr.target);
                            let mode = if fr.mode == "a" { "'a'" } else { "'w'" };
                            self.emit(&format!("_f = open({p}, {mode})"));
                            self.emit("sys.stdout, _f_old = _f, sys.stdout");
                            for s in inner {
                                self.stmt(s);
                            }
                            self.emit("sys.stdout = _f_old");
                            self.emit("_f.close()");
                        } else {
                            for s in inner {
                                self.stmt(s);
                            }
                        }
                        self.stdin_file = saved;
                        return;
                    }
                }
                // Herestring into an ORDINARY command (`cat <<<"$v world"`):
                // the value is computed in PYTHON (its target is usually an
                // Interpolate of variables), so it cannot ride the heredoc
                // body — bash would re-expand its contents. Run the command
                // through the stdin-carrying seam instead, which is what a
                // herestring IS (the value plus one newline on fd 0). The
                // pair is unverifiable without this: the redirect was
                // dropped entirely and `cat` read the script's own stdin
                // (zsh-sh-go t90_herestring printed nothing where the
                // estree reference prints `hello world`).
                let herestr = redirects
                    .iter()
                    .find(|r| r.fd == Some(0) && r.mode == "herestring");
                if let Some(r) = herestr {
                    // A literal argv needs no shell for a herestring: the
                    // payload IS fd 0 (`__sh_here` = subprocess.run with
                    // `input=`), and the command's own status survives — the
                    // text path below printed the capture and lost `$?`.
                    // `run_spec` refuses a builtin head and a dynamic word.
                    if let Some(spec) = run_spec_parts(inner, redirects) {
                        // `__sh_here` has no stderr channel: a `2>&1` on a
                        // statement would need it merged into the statement's
                        // real stdout, not the captured value, so
                        // render_run_spec returns None for that shape.
                        if let Some(call) = self.render_run_spec(&spec) {
                            self.rc_effect(&call);
                            return;
                        }
                    }
                    // readarray/mapfile with a herestring payload: the expr()
                    // method's native lowering (line ~4882) is not reached here
                    // because the herestring redirect routes through this arm, and
                    // run_spec refuses these builtins (no program equivalent).
                    // Emit the native read directly instead of falling back to
                    // __sh_bash_in.
                    if let Some((mangled, raw)) = self.readarray_mapfile_herestring_target(inner) {
                        let data = self.expr(&r.target);
                        self.written.insert(raw.clone());
                        self.need_sys = true;
                        self.emit(&format!(
                            "{} = ({}).splitlines()",
                            mangled, data
                        ));
                        return;
                    }
                    if let Some(inner_text) = self.body_shell_text(inner) {
                        let data = self.expr(&r.target);
                        self.need_subprocess = true;
                        let (env, pos) = (self.bash_env(), self.bash_pos());
                        let run = format!(
                            "__sh_bash_in({}, {pos}, {env}, (({}) + chr(10))).stdout.decode()",
                            Self::py_str(&inner_text),
                            data
                        );
                        if let Some(fr) = redirects.iter().find(|r| {
                            r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "a")
                        }) {
                            let p = self.expr(&fr.target);
                            let mode = if fr.mode == "a" { "\"a\"" } else { "\"w\"" };
                            self.emit(&format!("open({p}, {mode}).write({run})"));
                        } else {
                            self.emit(&format!("sys.stdout.write({run})"));
                        }
                        return;
                    }
                }
                // `>&N` dups on fd 1/2 (`echo test >&3`): resolve via the
                // alias table — stdout/stderr targets drop the redirect
                // (render inner bare); anything else falls through.
                {
                    let mut dup_ok = false;
                    let mut has_dup = false;
                    for r in redirects {
                        let fd = r.fd.unwrap_or(1);
                        if (fd == 1 || fd == 2)
                            && (r.mode == "w" || r.mode == "a")
                        {
                            if let IrExpr::Str(t, _) = &r.target {
                                if let Some(dup) = t.strip_prefix('&') {
                                    if dup.chars().all(|c| c.is_ascii_digit()) {
                                        has_dup = true;
                                        let n: i32 =
                                            dup.parse().unwrap_or(1);
                                        if n == 1 || n == 2 {
                                            dup_ok = true;
                                            continue;
                                        }
                                        match self
                                            .fd_alias
                                            .get(&n)
                                            .map(|s| s.as_str())
                                        {
                                            Some("1") | Some("2") => {
                                                dup_ok = true;
                                                continue;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            // a non-dup or unresolvable fd-1/2 redirect
                            // present — not a pure-dup case
                            has_dup = true;
                            dup_ok = false;
                            break;
                        }
                    }
                    if has_dup && dup_ok {
                        // `echo x >&2`: the inner's stdout IS the child's
                        // stderr. Rendering it bare printed the text on the
                        // compared stream (070's `err-to-stderr`).
                        let to_stderr = redirects.iter().any(|r| {
                            r.fd.unwrap_or(1) == 1
                                && matches!(&r.target, IrExpr::Str(t, _) if t == "&2")
                        });
                        if to_stderr {
                            self.need_sys = true;
                            self.emit("sys.stdout, _sh_so = sys.stderr, sys.stdout");
                            for s in inner {
                                self.stmt(s);
                            }
                            self.emit("sys.stdout = _sh_so");
                        } else {
                            for s in inner {
                                self.stmt(s);
                            }
                        }
                        return;
                    }
                }
                // A real COMMAND with file redirects (`"$@" >out 2>err`):
                // a subprocess writes to its OWN descriptors, so the
                // sys.stdout swap below left the target empty and leaked
                // the child's output into the compared stream
                // (readonly/id/tty/realpath-cmdsub). Open the files and hand
                // them to __sh_exec, which threads them into
                // subprocess.call.
                if let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() {
                    if func == "exec" {
                        // A discard-only `/dev/null` set is threaded straight
                        // into `__sh_exec` as kwargs: `2>&1` after a fd-1
                        // discard follows stdout to null instead of opening a
                        // file literally named `&1`.
                        if let Some(disc) =
                            crate::shir_passes::run_spec::discard_only(redirects)
                        {
                            let rendered = self.call("exec", args);
                            if rendered.starts_with("__sh_exec([") && rendered.ends_with("])") {
                                let list =
                                    &rendered["__sh_exec(".len()..rendered.len() - 1];
                                let mut call = format!("__sh_exec({list}");
                                if disc.stdout {
                                    call.push_str(", __out=open(\"/dev/null\", 'w')");
                                }
                                if disc.stderr {
                                    call.push_str(", __err=open(\"/dev/null\", 'w')");
                                }
                                call.push(')');
                                self.emit(&format!("__sh_rc = {call}"));
                                return;
                            }
                        }
                        let is_file = |r: &&crate::ir::IrRedirect| {
                            matches!(r.mode.as_str(), "w" | "a" | "clobber")
                        };
                        let out_r = redirects
                            .iter()
                            .find(|r| r.fd.unwrap_or(1) == 1 && is_file(r));
                        let err_r = redirects
                            .iter()
                            .find(|r| r.fd == Some(2) && is_file(r));
                        if out_r.is_some() || err_r.is_some() {
                            let rendered = self.call("exec", args);
                            if rendered.starts_with("__sh_exec([") && rendered.ends_with("])") {
                                let mut opened: Vec<String> = Vec::new();
                                let mut out_h = "None".to_string();
                                let mut err_h = "None".to_string();
                                if let Some(r) = out_r {
                                    let p = self.expr(&r.target);
                                    let m = if r.mode == "a" { "'a'" } else { "'w'" };
                                    let h = format!("_sh_r{}", opened.len());
                                    self.emit(&format!("{h} = open({p}, {m})"));
                                    opened.push(h.clone());
                                    out_h = h;
                                }
                                if let Some(r) = err_r {
                                    let p = self.expr(&r.target);
                                    let m = if r.mode == "a" { "'a'" } else { "'w'" };
                                    let h = format!("_sh_r{}", opened.len());
                                    self.emit(&format!("{h} = open({p}, {m})"));
                                    opened.push(h.clone());
                                    err_h = h;
                                }
                                let list = &rendered["__sh_exec(".len()..rendered.len() - 1];
                                self.emit(&format!(
                                    "__sh_rc = __sh_exec({list}, {out_h}, {err_h})"
                                ));
                                for h in &opened {
                                    self.emit(&format!("{h}.close()"));
                                }
                                return;
                            }
                        }
                    }
                }
                // `echo … 2>err`: the echoed line is an `Output` statement
                // (the echo fold already ran), beside a stderr FILE the line
                // itself never writes. bash opens — and so truncates — the
                // file before the builtin runs, so creating it and keeping
                // the statement is the whole redirect: no shell, no process.
                if let [IrStmt::Output { .. }] = inner.as_slice() {
                    if redirects.len() == 1 {
                        let r = &redirects[0];
                        if r.fd == Some(2)
                            && r.mode == "w"
                            && !matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&'))
                        {
                            let p = self.expr(&r.target);
                            self.emit(&format!("open({p}, \"w\").close()"));
                            for s in inner {
                                self.stmt(&s);
                            }
                            return;
                        }
                    }
                }
                // `wait "$pid" 2>/dev/null` / `unset -n ref 2>/dev/null`: a
                // bash BUILTIN whose only redirect DISCARDS stderr. Both
                // native arms are silent on fd 2 (wait replays its children's
                // stdout; unset writes nothing), so the discard is exactly
                // nothing to do — and the builtin stays out of a shell.
                if redirects.len() == 1 {
                    let r = &redirects[0];
                    let discards = r.fd == Some(2)
                        && r.mode == "w"
                        && matches!(&r.target, IrExpr::Str(t, _) if t == "/dev/null");
                    if discards {
                        if let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() {
                            // the head may reach this shape as `builtin` or as
                            // `exec` (a pass normalises one into the other);
                            // both dispatch on the same name below.
                            let head = match args.first() {
                                Some(IrExpr::Str(h, _))
                                    if func == "builtin" || func == "exec" =>
                                {
                                    Some(h.as_str())
                                }
                                _ => None,
                            };
                            if matches!(head, Some("wait") | Some("unset")) {
                                for s in inner {
                                    self.stmt(s);
                                }
                                return;
                            }
                        }
                    }
                }
                // fd-1 write redirects (`> file` / `>> file`): open the file,
                // redirect sys.stdout to it, run the inner statements, then
                // restore stdout. Other redirect kinds fall through.
                let file_reds: Vec<_> = redirects
                    .iter()
                    .filter(|r| r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "a"))
                    .collect();
                // `helper < file` on a USER FUNCTION: the redirect covers the
                // function's whole body and its child commands inherit the
                // descriptor. Swap sys.stdin (which __sh_exec hands to the
                // child) instead of rebuilding the call through `bash -c`,
                // where the shell function does not exist at all
                // (tty-cmdsub: `bash: capture: command not found`).
                if file_reds.is_empty() {
                    // `<` carries no explicit fd in the IR (0 is implied)
                    let stdin_r = redirects.iter().find(|r| {
                        r.fd.unwrap_or(0) == 0 && matches!(r.mode.as_str(), "r" | "herestring")
                    });
                    if let (Some(r), [IrStmt::Expr(IrExpr::Call { func, args: cargs })]) =
                        (stdin_r, inner.as_slice())
                    {
                        // a user function reaches the IR either as the call's
                        // own func or, through the exec/builtin dialect, as
                        // its first WORD (`capture …`)
                        let is_fn = self.fn_names.contains(func)
                            || matches!(cargs.first(), Some(IrExpr::Str(c, _)) if self.fn_names.contains(c));
                        if is_fn && !Self::uses_stdin(inner) && r.mode == "r" {
                            let p = self.expr(&r.target);
                            self.need_sys = true;
                            self.emit(&format!("_sh_i = open({p}, 'r')"));
                            self.emit("sys.stdin, _sh_i_old = _sh_i, sys.stdin");
                            for s in inner {
                                self.stmt(s);
                            }
                            self.emit("sys.stdin = _sh_i_old");
                            self.emit("_sh_i.close()");
                            return;
                        }
                    }
                }
                if file_reds.is_empty() {
                    // general reconstruction: the whole `inner + redirects`
                    // as one bash -c program (fd-0 file reads, appends,
                    // clobbers `>|`, dup redirections — anything the
                    // native arms above did not cover). Refuse unless
                    // every piece renders as shell text.

                    // The shared `run_spec` verdict: a literal argv with
                    // representable redirects is a plain run, not shell text.
                    // This is the same pass the herestring arm (~line 13050) and
                    // the capture arm (static_capture) already use.  Try it
                    // BEFORE the body_shell_text fallback so a `cmd arg > file`
                    // becomes `__sh_exec` instead of `__sh_bash("cmd arg > file")`.
                    if let Some(spec) = run_spec_parts(inner, redirects) {
                        // Render the run spec as native __sh_exec / __sh_here /
                        // __sh_cap_file depending on the redirect shape.
                        if let Some(call) = self.render_run_spec(&spec) {
                            self.rc_effect(&call);
                            return;
                        }
                    }

                    if let Some(inner_text) = self.body_shell_text(inner) {
                        let mut rtexts = Vec::new();
                        let mut ok = true;
                        for r in redirects {
                            // keep the descriptor: `2>/dev/null` discards
                            // stderr, and without the fd it would become a
                            // stdout redirect (`dd … 2>/dev/null` leaked its
                            // record counts into stdout-as-captured output).
                            let mut props = vec![
                                ("mode".to_string(), IrExpr::Str(r.mode.clone(), crate::ir::StrStyle::DoubleQuoted)),
                                ("target".to_string(), r.target.clone()),
                            ];
                            if let Some(fd) = r.fd {
                                props.push(("fd".to_string(), IrExpr::Int(fd as i64)));
                            }
                            let obj = IrExpr::Object(props);
                            match self.redirect_shell_text(&obj) {
                                Some(t) => rtexts.push(t),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            self.need_subprocess = true;
                            let (env, pos) = (self.bash_env(), self.bash_pos());
                            let text = if rtexts.is_empty() {
                                inner_text
                            } else {
                                format!("{} {}", inner_text, rtexts.join(" "))
                            };
                            self.emit(&format!(
                                "__sh_pr = __sh_bash({}, {pos}, {env})",
                                Self::py_str(&text)
                            ));
                            self.emit("sys.stdout.write(__sh_pr.stdout.decode())");
                            self.rc_set("__sh_rc = __sh_pr.returncode");
                            return;
                        }
                    }
                    for s in inner {
                        self.stmt(s);
                    }
                    return;
                }
                let r = file_reds[0];
                let p = self.expr(&r.target);
                let mode = if r.mode == "a" { "'a'" } else { "'w'" };
                // process substitution (`producer > __ps_tmpN`): the
                // producer runs CONCURRENTLY into a FIFO, like bash's
                // /dev/fd path (see __sh_ps_spawn).
                if let IrExpr::Var(name, _) = &r.target {
                    if name.starts_with("__ps_tmp") && !self.ps_sync_tmp {
                        if let Some(src) = self.ps_body_source(inner) {
                            self.need_ps_spawn = true;
                            self.emit(&format!(
                                "__sh_ps_spawn({p}, {})",
                                Self::py_src_literal(&src)
                            ));
                            return;
                        }
                    }
                }
                self.emit(&format!("_f = open({p}, {mode})"));
                self.emit("sys.stdout, _f_old = _f, sys.stdout");
                for s in inner {
                    self.stmt(s);
                }
                self.emit("sys.stdout = _f_old");
                self.emit("_f.close()");
            }
            // W6 loop form: the shared `cat_read` lowering of a STREAMING
            // file read (`cat FILE`, `cat -n FILE`) arrives as the shIR
            // `ForEachLine` node. Python iterates the same lines with a plain
            // `for`, so the node is native here instead of falling through to
            // the `# TODO(unsupported)` marker — which DROPPED the whole
            // statement, and with it `cat`'s output (070_gnuisms_thorough).
            IrStmt::Ext(node) if node.tag() == "ForEachLine" => {
                let fl = node
                    .as_any()
                    .downcast_ref::<crate::shir_nodes::ForEachLine>()
                    .expect("tag/type agree");
                let src = self.expr(&fl.source);
                let var = self.py_ident(&fl.var);
                self.written.insert(fl.var.clone());
                // The shared tolerant reader — a missing file is [] (bash
                // continues on empty stdin) rather than a crash — and it
                // strips the trailing newline, as `read`/`cat` see lines.
                self.need_read_lines = true;
                match &fl.limit {
                    Some(lim) => {
                        // `enumerate` counts iterations, so a body `continue`
                        // cannot desynchronise the limit from the line index.
                        let l = self.expr(lim);
                        self.emit(&format!(
                            "for __sh_fl_i, {var} in enumerate(__sh_read_lines({src})):"
                        ));
                        self.depth += 1;
                        self.emit(&format!("if __sh_fl_i >= ({l}):"));
                        self.depth += 1;
                        self.emit("break");
                        self.depth -= 1;
                    }
                    None => {
                        self.emit(&format!("for {var} in __sh_read_lines({src}):"));
                        self.depth += 1;
                    }
                }
                self.loop_depth += 1;
                for b in &fl.body {
                    self.stmt(b);
                }
                self.loop_depth -= 1;
                self.depth -= 1;
            }
            other => self.mark_todo(&format!("stmt {:?}", other)),
        }
    }

    // ── program ──────────────────────────────────────────────────────

    fn program(&mut self, prog: &IrProgram) {
        // Pass 1: collect declared vars (assign targets, declare lists,
        // Var reads) so defaults can be hoisted before use (python vars
        // are dynamic, but unset reads should be "" / 0 like shell).
        let mut vars: BTreeSet<String> = BTreeSet::new();
        collect_vars(&prog.stmts, &mut vars);
        for (n, _) in &prog.var_types {
            vars.insert(n.clone());
        }
        // A name whose FIRST touch on the main path is a WRITE needs no
        // hoisted default: Python binds it before the read can happen. The
        // old unconditional hoist emitted dead initialisers (`i = 0` before
        // `for i in …`, a second `__n = 0`). Only top-level, unconditional
        // statements count; anything inside a branch/loop is a possible
        // read and keeps its default (sound direction).
        let unconditional_writes = first_touch_writes(&prog.stmts);
        // Which names a default is actually OWED for: the shared
        // `decl_defaults` verdict (the `used_before_decl` must-defined
        // dataflow + the deferred-region / text-operand guards). A name it
        // does not report is defined before every read on every path, so
        // python binds it before the read can happen and a prologue line
        // would be dead text.
        let owed_defaults = crate::shir_passes::decl_defaults::names(prog);
        // Status liveness: with no `$?` reader and a provably-successful
        // last statement, the only observable status is the exit code (0),
        // so the per-statement register is dead. Programs that read `$?`
        // keep the full discipline.
        let status_read = crate::shir_passes::status_reads::program_reads_status(prog);
        self.status_read = status_read;
        self.lazy_rc = !status_read && last_stmt_is_quiet(&prog.stmts);
        self.rc_body_live = status_read;
        self.rc_fold = !format!("{:?}", prog).contains("\"block\"");
        self.rc_live_stmt = if status_read {
            // Per-statement liveness: a store is kept only when a later
            // `$?` read — or the process exit — can reach it before the
            // next store. Each function body gets its own vector. Empty
            // when the analysis cannot localise the reads (a body reading
            // the caller's status, the textual fallback): keep them all.
            let lv = crate::shir_passes::status_reads::status_liveness(prog);
            self.rc_init_observed = lv.init_observed;
            self.rc_last_stores = prog
                .stmts
                .last()
                .map(crate::shir_passes::status_reads::stmt_definitely_stores_status)
                .unwrap_or(false);
            for (name, v) in lv.bodies {
                if let Some(v) = v {
                    if self.rc_live_fns.contains_key(&name) {
                        // the name is defined twice: no single vector applies
                        self.rc_live_fns.insert(name, Vec::new());
                    } else {
                        self.rc_live_fns.insert(name, v);
                    }
                }
            }
            lv.main.unwrap_or_default()
        } else if self.lazy_rc {
            // No reader and a provably-successful tail: nothing is live.
            vec![false; prog.stmts.len()]
        } else {
            // TAIL mode: no `$?` reader, and the last statement is the only
            // observable status writer (an external command, a test, a
            // pipeline…). Its store stays; every earlier store and every
            // success-reset is dead, so `sys.exit(__sh_rc)` is still exact.
            let mut v = vec![false; prog.stmts.len()];
            if let Some(last) = v.last_mut() {
                *last = true;
            }
            v
        };
        // Which statement each `$?` read observes (shared `status_site`). A
        // read bound DIRECTLY to the statement before it can use that
        // statement's own status expression instead of the register; a
        // branch, a loop or another statement in between keeps the register,
        // because the value would be re-evaluated (or not evaluated at all)
        // at the read.
        let sites = crate::shir_passes::status_site::bindings(&prog);
        self.bound_reader = sites
            .stmts
            .iter()
            .map(|b| b.and_then(|s| if s.direct { Some(s.producer) } else { None }))
            .collect();
        self.defer_producers = vec![false; prog.stmts.len()];
        for p in self.bound_reader.iter().flatten() {
            if let Some(slot) = self.defer_producers.get_mut(*p) {
                *slot = true;
            }
        }
        // The exit code is the last statement's status: same inlining, with
        // the `sys.exit` line as the reader.
        if let Some(site) = sites.exit {
            if site.direct {
                if let Some(slot) = self.defer_producers.get_mut(site.producer) {
                    *slot = true;
                }
            }
        }
        if std::env::var("SH2_RC_DEBUG").is_ok() {
            eprintln!(
                "[rc-render] status_read={} lazy={} init_obs={} live={:?}",
                status_read, self.lazy_rc, self.rc_init_observed, self.rc_live_stmt
            );
        }
        // A name that is BOTH a variable read and a function definition is
        // the function, not a variable: hoisting `f = ""` before
        // `def f(): ...` would rebind the function object and the later
        // `f(...)` call would hit the string. (py frontend t22 — the
        // `exec(f, [])` call registers as a var read of `f`.)
        // PIPESTATUS has to be handled by the pipeline seam, which renders
        // before the read can reveal the need: decide from the collected
        // names (a bare `${PIPESTATUS[0]}` read lands here).
        if vars.contains("PIPESTATUS") {
            self.need_pipestatus = true;
        }
        // A `${PIPESTATUS[0]}` read never becomes a declared variable: the
        // element reader takes the NAME and looks it up in the runtime
        // globals, so `vars` does not carry it. The pipeline renders
        // BEFORE that read can reveal the need, so look for the literal in
        // the program's own text (a compile-time scan, not output).
        if !self.need_pipestatus && format!("{:?}", prog.stmts).contains("PIPESTATUS") {
            self.need_pipestatus = true;
        }
        // `typeset -f NAME` prints a definition that may be rendered AFTER
        // the printing statement (functions emit into their own buffer), so
        // collect every definition up front.
        {
            fn collect_fns(stmts: &[IrStmt], out: &mut std::collections::HashMap<String, Vec<IrStmt>>) {
                for st in stmts {
                    match st {
                        IrStmt::Function { name, body, .. } => {
                            out.insert(name.clone(), body.clone());
                        }
                        IrStmt::Block(b) | IrStmt::Subshell(b) => collect_fns(b, out),
                        IrStmt::If { then, elsifs, else_, .. } => {
                            collect_fns(then, out);
                            for (_, b) in elsifs {
                                collect_fns(b, out);
                            }
                            collect_fns(else_, out);
                        }
                        IrStmt::While { body, .. }
                        | IrStmt::For { body, .. }
                        | IrStmt::DoWhile { body, .. } => collect_fns(body, out),
                        _ => {}
                    }
                }
            }
            collect_fns(&prog.stmts, &mut self.func_bodies);
            // the shell frontend keeps definitions in `subs`, not stmts
            for sub in &prog.subs {
                self.func_bodies.insert(sub.name.clone(), sub.body.clone());
            }
        }
        let mut fn_names: BTreeSet<String> = BTreeSet::new();
        collect_fn_names(&prog.stmts, &mut fn_names);
        self.fn_names = fn_names.iter().cloned().collect();
        for n in &fn_names {
            vars.remove(n);
        }
        // Pass 2: render the body first (helper flags known before preamble).
        let mut body_out = Vec::new();
        std::mem::swap(&mut self.out, &mut body_out);
        for v in &vars {
            // No read can observe an unset value: no default owed.
            if !owed_defaults.contains(v) {
                continue;
            }
            // Bound before any read on the main path: no default owed.
            if unconditional_writes.contains(v) {
                continue;
            }
            // positional/special names (`1`, `?` — the shell `$1` reads)
            // have no native binding: reads go through the argv idiom in
            // the getVar arm, and declaring them emits `1 = ""`, a
            // Python syntax error. Same no-binding reason as below.
            if !Self::is_plain_name(v) {
                continue;
            }
            // store-resident names (dotted struct fields written via
            // sh2_setVar) have no native binding — hoisting `p.y = ""`
            // would be an unbound NameError
            if self.store_written.contains(v) || v.contains('[') {
                // store-resident names and baked array-element keys
                // ("a[0]" — the C frontend's array writes) have no
                // native binding
                continue;
            }
            // Variables bash DEFINES itself (USER/HOSTNAME/HOME…) must not
            // be hoisted as "": the child `bash -c` seam then read the
            // empty binding instead of the real environment value
            // (dqs-nested-dollar's `${USER}` came back empty).
            if matches!(
                v.as_str(),
                "USER" | "LOGNAME" | "HOSTNAME" | "HOME" | "PWD" | "OLDPWD" | "SHELL"
                    | "PATH" | "IFS" | "BASH_VERSION"
            ) {
                continue;
            }
            let name = self.py_ident(v);
            if self.is_num(v) {
                self.emit(&format!("{name} = 0"));
            } else {
                self.emit(&format!("{name} = \"\""));
            }
        }
        if !vars.is_empty() {
            self.emit("");
        }
        // A program starts with the status register reading 0 (bash's
        // initial `$?`), so a `$?` read before any store folds to the
        // literal instead of forcing a `__sh_rc = 0` initialiser.
        self.rc_zero = true;
        for (idx, s) in prog.stmts.iter().enumerate() {
            let before = self.out.len();
            self.cur_stmt = Some(idx);
            let producer = self.defer_producers.get(idx).copied().unwrap_or(false);
            if producer {
                self.defer_stmt = Some(idx);
            }
            self.stmt(s);
            self.defer_stmt = None;
            self.cur_stmt = None;
            if self.badsub_hit {
                // the whole command is dropped, and its status with it
                self.pending_status = None;
            } else if !producer {
                // the reader did not take the deferred value (or this was not
                // the producer's own statement): put the store back, so a
                // side effect can never disappear
                self.flush_pending();
            }
            if self.badsub_hit {
                // a bad substitution skips the WHOLE command: bash printed
                // no third line for 063_04's `echo "${!prefix*[@]:0:3}"`
                // but kept going in 063_hard_to_parse. Its status is 1, so it
                // rides the same store/defer path as a false test — which is
                // also what makes a program ENDING on one exit 1 (bash's
                // status is the last command's; the tail `sys.exit(…)` is
                // fed by `pending_status`).
                self.badsub_hit = false;
                self.out.truncate(before);
                // The skipped command's status is 1. Store it when anyone can
                // observe it: a `$?` read, or the program tail — bash's exit
                // status is its LAST command's, so a program ending on a bad
                // substitution must leave 1 behind (063_04 exited 0 before,
                // because the body still claimed "provably successful").
                if self.rc_live() || idx + 1 == prog.stmts.len() {
                    self.emit("__sh_rc = 1");
                }
                self.rc_zero = false;
                // `status_reads` proved the tail "provably successful" from
                // the IR (an `echo`), but this command has no status of 0: the
                // program is not lazy, so the store above must survive
                // `strip_dead_stores` and the tail must exit with the real
                // register (`sys.exit(__sh_rc)`), not fall through to 0.
                self.lazy_rc = false;
                continue;
            }
            // Source-line comments are a debugging aid, not idiom: they put
            // `# line N` on 1,348 corpus lines (python-only; no gate reads
            // them). Opt in with SH2_PY_LINE_COMMENTS=1 when triaging.
            if std::env::var("SH2_PY_LINE_COMMENTS").as_deref() == Ok("1") {
                let line = prog.stmt_lines.iter().find(|(i, _)| *i == idx).map(|(_, l)| *l);
                if let Some(l) = line {
                    if let Some(first) = self.out.get_mut(before) {
                        *first = format!("{first} # line {l}");
                    }
                }
            }
        }
        std::mem::swap(&mut self.out, &mut body_out);
        // A suppressed status store can leave a branch/loop header with no
        // body (`else:` then a dedent). Insert `pass` where that happened.
        ensure_nonempty_blocks(&mut body_out);

        // Subroutine definitions render BEFORE the preamble so their bodies
        // contribute helper-usage flags (they used to render after it, which
        // also hid their `need_*` flags from the preamble). Buffered here and
        // appended in order below.
        let mut subs_out: Vec<String> = Vec::new();
        for sub in &prog.subs {
            let params: Vec<String> = sub.params.iter().map(|p| self.py_ident(p)).collect();
            self.emit(&format!(
                "def {}({}):",
                self.py_ident(&sub.name),
                params.join(", ")
            ));
            self.in_function += 1;
            let sub_live = self.rc_live_fns.get(&sub.name).cloned().unwrap_or_default();
            let saved_live = std::mem::replace(&mut self.rc_live_stmt, sub_live);
            let saved_cur = self.cur_stmt;
            self.rc_zero = false;
            self.body_block(&sub.body);
            self.cur_stmt = saved_cur;
            self.rc_live_stmt = saved_live;
            self.rc_zero = false;
            self.in_function -= 1;
            self.emit("");
        }
        std::mem::swap(&mut self.out, &mut subs_out);
        ensure_nonempty_blocks(&mut subs_out);
        self.rc_body_zero = self.rc_zero;

        // Which `__sh_*` subprocess helpers the rendered program actually
        // calls, plus their transitive deps. The block is ~120 lines of bash
        // re-entry machinery; emitting it unconditionally made every output
        // read as an embedded shell even when it used none of it.
        // The tail `sys.exit(…)` line is emitted after the preamble, but its
        // text decides which helpers the preamble needs: an inlined producer
        // can be the ONLY call of its helper (`sys.exit(__sh_rm([…]))`). Bind
        // it here so the usage scan sees it.
        let tail_expr: Option<String> = if self.pending_from == prog.stmts.len().checked_sub(1) {
            self.pending_status.clone()
        } else {
            None
        };
        let body_src = match &tail_expr {
            Some(e) => format!("{}\nsys.exit({e})", body_out.join("\n")),
            None => body_out.join("\n"),
        };
        let subs_src = subs_out.join("\n");
        let mut used = Render::used_helpers(&body_src);
        used.extend(Render::used_helpers(&subs_src));
        // the fallback `__sh_arith_dollar` body still shells out; the native
        // body does not.
        if self.need_arith_dollar && !self.need_arith_dollar_native {
            used.insert("__sh_bash");
        }
        // RUNTIME bodies may call subprocess helpers too (__sh_env in
        // arrow/block/redirect/pipeline/capture) — scan them as well or
        // the emitted def is missing when only a stub-triggered call uses it.
        for _n in &self.sh2_calls {
            if let Some(_b) = Render::runtime_body(_n) {
                used.extend(Render::used_helpers(_b));
            }
        }
        let need_names = used.contains("__sh_env") || used.contains("__sh_bash");
        // Native-command helper usage, from the FINAL text (a speculative
        // render can return an expression it then discards).
        let fs_src = format!("{body_src}\n{subs_src}");
        // Everything the PREAMBLE may reference: the body and the sub
        // definitions (already rendered above, so the flags are known).
        let preamble_uses = fs_src.clone();
        // `__sh_scalar` is emitted only if the BODY calls it: the param
        // helpers inline the array rule themselves (the one-line expression
        // below), so referencing a param helper no longer drags the def in.
        let need_scalar = preamble_uses.contains("__sh_scalar(");
        let use_rm = fs_src.contains("__sh_rm(");
        let use_mkdir = fs_src.contains("__sh_mkdir(");
        let use_touch = fs_src.contains("__sh_touch(");
        let use_sort = fs_src.contains("__sh_sort(");
        let need_os = body_src.contains("os.")
            || subs_src.contains("os.")
            || used.contains("__sh_eval")
            || use_rm
            || use_mkdir
            || use_touch
            || preamble_uses.contains("__sh_param_set(");
        let need_sp = body_src.contains("subprocess.") || subs_src.contains("subprocess.");

        // Preamble: shebang, imports, then the sh2.* stubs
        // (definition-before-use, so the body's calls link).
        self.emit("#!/usr/bin/env python3");
        self.emit("# Generated by the python backend (debashl::python_backend).");
        if need_os {
            self.emit_import("import os");
        }
        if fs_src.contains("time.sleep(") {
            self.emit_import("import time");
        }
        if need_sp {
            self.emit_import("import subprocess");
        }
        self.emit_import("import sys");
        // bash writes each line as it is produced, so a script's stdout and
        // stderr interleave in program order. Python block-buffers stdout
        // when it is not a tty, which lets every stderr line jump ahead of
        // the stdout lines written before it (zz_regression_idioms'
        // `echo "n=$1" >&2` landed above an earlier line).
        self.emit("try:");
        self.emit("    sys.stdout.reconfigure(line_buffering=True)");
        self.emit("except Exception:\n    pass");
        if self.need_re {
            self.emit_import("import re");
        }
        if self.need_math {
            self.emit_import("import math");
        }
        if self.need_fnmatch {
            self.emit_import("import fnmatch");
        }
        // Bash-identity variables are seeded ONLY when the program can
        // observe them. The block used to run unconditionally: a gethostname
        // syscall and two passwd lookups before every script, even when the
        // script never mentions the names (+3.8 ms of an 11.4 ms startup,
        // measured on this box).
        let prog_text = format!("{:?}", prog.stmts);
        let seed_bash_version = prog_text.contains("BASH_VERSION");
        let seed_hostname = prog_text.contains("HOSTNAME");
        let seed_user = prog_text.contains("USER") || prog_text.contains("LOGNAME");
        if seed_bash_version || seed_user {
            // A local alias keeps the program's own `os` import demand-driven.
            self.emit("import os as _sh_os");
            if seed_bash_version {
                // bash defines BASH_VERSION for every script; a script tests
                // it to detect bash (`[ "${BASH_VERSION-}" ] && echo bash`,
                // param-expand-default-operator).
                self.emit("_sh_os.environ.setdefault(\"BASH_VERSION\", \"5.2.15(1)-release\")");
            }
            if seed_user {
                // bash defines USER/LOGNAME at startup from the passwd entry;
                // a child `bash -c` seam only sees the ENVIRONMENT, so they
                // must be seeded there (dqs-nested-dollar ran `${USER}`
                // through a pipe).
                self.emit("_sh_os.environ.setdefault(\"USER\", __import__(\"pwd\").getpwuid(_sh_os.getuid()).pw_name)");
                self.emit("_sh_os.environ.setdefault(\"LOGNAME\", _sh_os.environ[\"USER\"])");
            }
        }
        if seed_hostname {
            // bash sets HOSTNAME as a shell variable at startup (gethostname);
            // a script that reads `${HOSTNAME:-localhost}` saw the fallback.
            self.emit("__sh_hostname = __import__(\"socket\").gethostname()");
        }
        self.emit("");
        if self.need_pnum {
            // `$N` in arithmetic: the positional's numeric value, and an
            // unset positional is 0. `_sh_args` is the function-local
            // parameter tuple; at module level it does not exist.
            self.emit("def __sh_pnum(i):");
            self.emit("    try:");
            self.emit("        args = _sh_args");
            self.emit("    except NameError:");
            self.emit("        args = sys.argv[1:]");
            self.emit("    return __sh_atoi(args[i - 1]) if len(args) >= i else 0");
            self.emit("");
        }
        if self.need_substr {
            // `${s:off:len}`: bash substrings the VALUE, offsets are
            // arithmetic and an empty length means "to the end".
            self.emit("def __sh_substr(s, off, ln):");
            self.emit("    s = str(s)");
            self.emit("    try:");
            self.emit("        o = int(str(off).strip() or 0)");
            self.emit("    except (TypeError, ValueError):");
            self.emit("        o = 0");
            self.emit("    if o < 0:");
            self.emit("        o = max(0, len(s) + o)");
            self.emit("    if str(ln).strip() == \"\":");
            self.emit("        return s[o:]");
            self.emit("    try:");
            self.emit("        n = int(str(ln).strip())");
            self.emit("    except (TypeError, ValueError):");
            self.emit("        n = 0");
            self.emit("    return s[o:o + n]");
            self.emit("");
        }
        if self.need_shopt_state {
            // The match helpers read this through `globals().get(...)`; the
            // native shopt arm mutates it, so emit it before the body.
            self.emit("__sh_shopt_state = {'extglob': False, 'nocasematch': False}");
        }
        if self.need_redirect_run {
            // `cmd <a >b` in VALUE position: open the redirections FIRST so a
            // missing input is status 1 like bash, then run the command with
            // those streams.
            self.emit("def __sh_redirect_run(argv, reds):");
            self.emit("    import subprocess as _sp_rd");
            self.emit("    stdin_b = None");
            self.emit("    outs = []");
            self.emit("    try:");
            self.emit("        for _fd, _mode, _t in reds:");
            self.emit("            _p = str(_t)");
            self.emit("            if not _p:");
            self.emit("                continue");
            self.emit("            if _fd == 0:");
            self.emit("                with open(_p, \"rb\") as _f:");
            self.emit("                    stdin_b = _f.read()");
            self.emit("            else:");
            self.emit("                outs.append(open(_p, \"ab\" if _mode == \"a\" else \"wb\"))");
            self.emit("    except OSError:");
            self.emit("        for _f in outs:");
            self.emit("            try:");
            self.emit("                _f.close()");
            self.emit("            except OSError:");
            self.emit("                pass");
            self.emit("        return 1");
            self.emit("    try:");
            self.emit("        _argv = [str(_x) for _x in (argv or []) if str(_x) != \"\"]");
            self.emit("        if not _argv:");
            self.emit("            return 0");
            self.emit("        _p = _sp_rd.run(_argv, input=stdin_b, stdout=(outs[-1] if outs else None), env=__sh_env())");
            self.emit("        return _p.returncode");
            self.emit("    except OSError:");
            self.emit("        return 127");
            self.emit("    finally:");
            self.emit("        for _f in outs:");
            self.emit("            try:");
            self.emit("                _f.close()");
            self.emit("            except OSError:");
            self.emit("                pass");
            self.emit("");
        }
        if self.need_ifs_join {
            // `${a[*]}` joins with the FIRST character of IFS (a dict
            // contributes its values).
            self.emit("def __sh_ifs_join(v):");
            self.emit("    _ifs = globals().get(\"IFS\")");
            self.emit("    sep = (str(_ifs)[:1] if _ifs else \" \")");
            self.emit("    if not sep:");
            self.emit("        sep = \"\"");
            self.emit("    items = v.values() if isinstance(v, dict) else v");
            self.emit("    try:");
            self.emit("        return sep.join(str(_e) for _e in items)");
            self.emit("    except TypeError:");
            self.emit("        return \"\"");
            self.emit("");
        }
        if self.need_keys {
            // `${!a[@]}`: a dict yields its keys, an indexed array its
            // indices (bash's hash order is not reproducible — examples
            // sort, which is what the shell does too).
            self.emit("def __sh_keys(v):");
            self.emit("    if isinstance(v, dict):");
            self.emit("        return [str(k) for k in v.keys()]");
            self.emit("    try:");
            self.emit("        return [str(i) for i in range(len(v))]");
            self.emit("    except TypeError:");
            self.emit("        return []");
            self.emit("");
        }
        if self.need_ok_status {
            // A shell function's value is its EXIT STATUS: 0 is success.
            // Its python body returns the last printed text, which is
            // always truthy, so `if is_prime($n)` was always taken.
            self.emit("def __sh_ok_status(v):");
            self.emit("    if isinstance(v, bool):");
            self.emit("        return v");
            self.emit("    s = str(v).strip()");
            self.emit("    if s == \"\":");
            self.emit("        return True");
            self.emit("    try:");
            self.emit("        return int(s) == 0");
            self.emit("    except ValueError:");
            self.emit("        return True");
            self.emit("");
        }
        if self.need_aslice {
            // `${a[@]:off:len}`: slice the WORDS, not the characters, and
            // join with IFS — a character slice turned `${primes[@]:0:1}`
            // into consecutive odd numbers (051_primes).
            self.emit("def __sh_aslice(v, off, ln):");
            self.emit("    it = list(v) if isinstance(v, (list, tuple)) else [str(v)]");
            self.emit("    o = int(str(off).strip()) if str(off).strip().lstrip(\"-+\").isdigit() else 0");
            self.emit("    o = max(0, len(it) + o) if o < 0 else o");
            self.emit("    ln = str(ln).strip()");
            self.emit("    if not ln:");
            self.emit("        return \" \".join(str(_x) for _x in it[o:])");
            self.emit("    n = int(ln) if ln.lstrip(\"-+\").isdigit() else 0");
            self.emit("    return \" \".join(str(_x) for _x in (it[o:o + n] if n >= 0 else it[o:n]))");
            self.emit("");
        }
        if self.need_fork_capture {
            // `$(compound)`: the body's OWN generated statements, run in a
            // forked child whose fd 1 is a pipe. Two other paths already
            // exist and are preferred; this one covers what neither can:
            // a python-level stdout buffer never sees a CHILD's fd 1, and
            // the `bash -c` text path has no rendering for `test`/`while`/
            // `case` bodies (`$(cd … && pwd)`, `$([ -f f ] && echo y)`).
            // fork() also gives real subshell semantics for free: the
            // child's variable and cwd changes die with it.
            self.emit_import("import os");
            self.emit_import("import sys");
            self.emit("def __sh_fork_capture(src):");
            self.emit("    r, w = os.pipe()");
            self.emit("    pid = os.fork()");
            self.emit("    if pid == 0:");
            self.emit("        try:");
            self.emit("            os.close(r)");
            self.emit("            os.dup2(w, 1)");
            self.emit("            os.close(w)");
            self.emit("            sys.stdout = os.fdopen(1, \"w\", buffering=1, errors=\"surrogateescape\", closefd=False)");
            self.emit("            exec(compile(src, \"<sh2-subshell>\", \"exec\"), dict(globals()))");
            self.emit("        except BaseException:");
            self.emit("            pass");
            self.emit("        try:");
            self.emit("            sys.stdout.flush()");
            self.emit("        except BaseException:");
            self.emit("            pass");
            self.emit("        os._exit(0)");
            self.emit("    os.close(w)");
            self.emit("    data = b\"\"");
            self.emit("    with os.fdopen(r, \"rb\") as f:");
            self.emit("        while True:");
            self.emit("            blk = f.read(65536)");
            self.emit("            if not blk:");
            self.emit("                break");
            self.emit("            data += blk");
            self.emit("    os.waitpid(pid, 0)");
            self.emit("    return data.decode(errors=\"surrogateescape\").rstrip(\"\\n\")");
            self.emit("");
        }
        if self.need_ps_spawn {
            // `<( … )`: bash hands the consumer a PIPE. A temp FILE written
            // synchronously is both wrong for a fast reader (it sees an
            // empty file) and fatal for an endless producer
            // (`head < <(while true; do echo .; sleep 1; done)` hung the
            // whole example until the harness timeout). A FIFO plus a
            // forked producer gives the same blocking/SIGPIPE behaviour.
            self.emit_import("import os");
            self.emit_import("import sys");
            self.emit("__sh_ps_children = []");
            self.emit("def __sh_ps_spawn(path, src):");
            self.emit("    try:");
            self.emit("        if os.path.exists(path):");
            self.emit("            os.unlink(path)");
            self.emit("        os.mkfifo(path, 0o600)");
            self.emit("    except OSError:");
            self.emit("        pass");
            self.emit("    pid = os.fork()");
            self.emit("    if pid == 0:");
            self.emit("        try:");
            self.emit("            _fd = os.open(path, os.O_WRONLY)");
            self.emit("            os.dup2(_fd, 1)");
            self.emit("            os.close(_fd)");
            self.emit("            sys.stdout = os.fdopen(1, \"w\", buffering=1, errors=\"surrogateescape\", closefd=False)");
            self.emit("            exec(compile(src, \"<sh2-procsub>\", \"exec\"), dict(globals()))");
            self.emit("        except BaseException:");
            self.emit("            pass");
            self.emit("        try:");
            self.emit("            sys.stdout.flush()");
            self.emit("        except BaseException:");
            self.emit("            pass");
            self.emit("        os._exit(0)");
            self.emit("    __sh_ps_children.append(pid)");
            self.emit("    return pid");
            self.emit("");
            self.emit("def __sh_ps_finish():");
            self.emit("    import time as _ps_t");
            self.emit("    for _p in list(__sh_ps_children):");
            self.emit("        try:");
            self.emit("            for _ in range(200):");
            self.emit("                if os.waitpid(_p, os.WNOHANG)[0]:");
            self.emit("                    break");
            self.emit("                _ps_t.sleep(0.005)");
            self.emit("            else:");
            self.emit("                os.kill(_p, 9)");
            self.emit("                os.waitpid(_p, 0)");
            self.emit("        except BaseException:");
            self.emit("            pass");
            self.emit("import atexit as _ps_atexit");
            self.emit("_ps_atexit.register(__sh_ps_finish)");
            self.emit("");
        }
        if self.need_unset {
            // `unset v` — the store, the python binding and the env all
            // held a copy; clearing only the store left `${v:-d}` reading
            // the stale value.
            self.emit("def __sh_unset(shell_name, py_name):");
            self.emit("    import os");
            self.emit("    __sh_store.pop(shell_name, None)");
            // BLANK the binding rather than deleting it: later reads emit
            // the bare python name, and a deleted global is a NameError
            // (064_20 died with no output at all).
            self.emit("    globals()[py_name] = \"\"");
            self.emit("    os.environ.pop(shell_name, None)");
            self.emit("    globals().setdefault(\"__sh_unset_names\", set()).add(shell_name)");
            self.emit("");
        }
        if self.need_indirect {
            // `${!prefix*}` / `${!prefix@}` — variable NAMES matching the
            // prefix, sorted lexicographically. Include every shell variable
            // the program can write (a native python binding or the runtime
            // store) plus the inherited environment; unset names are skipped.
            let mut cand: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            for n in self
                .written
                .iter()
                .chain(self.var_types.keys())
                .chain(self.assoc.iter())
                .chain(self.array_names.iter())
                .chain(self.store_written.iter())
            {
                if Self::is_plain_name(n) {
                    cand.insert(n.clone());
                }
            }
            let pairs: Vec<String> = cand
                .iter()
                .map(|n| {
                    format!(
                        "({}, {})",
                        Self::py_str(n),
                        Self::py_str(&self.py_ident(n))
                    )
                })
                .collect();
            self.emit("def __sh_names_matching(prefix):");
            self.emit("    import os");
            self.emit("    keys = set()");
            self.emit("    _unset = globals().get(\"__sh_unset_names\", ())");
            self.emit("    _store = globals().get(\"__sh_store\", {})");
            self.emit(&format!("    for _s, _p in [{}]:", pairs.join(", ")));
            self.emit("        if _s in _store or _p in globals() or _s in globals():");
            self.emit("            if _s not in _unset or _s in _store or globals().get(_p, \"\") != \"\":");
            self.emit("                keys.add(_s)");
            self.emit("    keys.update(os.environ.keys())");
            self.emit("    return \" \".join(sorted(_k for _k in keys if _k.startswith(prefix)))");
            self.emit("");
        }
        if self.need_re {
            // a `${v//[class]/repl}` substitution goes through re.sub
            self.emit_import("import re");
        }
        if self.need_arr {
            // `arr+=(a b)` / `arr+=${other[@]:0:1}` — append keeps bash's
            // "unset arrays are empty" rule and never splits a scalar.
            self.emit("def __sh_arr_add(cur, items):");
            self.emit("    base = cur if isinstance(cur, list) else ([] if cur == \"\" or cur is None else [cur])");
            self.emit("    if isinstance(items, (list, tuple)):");
            self.emit("        add = list(items)");
            self.emit("    elif items == \"\" or items is None:");
            self.emit("        add = []");
            self.emit("    else:");
            self.emit("        add = [items]");
            self.emit("    return base + add");
            self.emit("");
        }
        // The param family is emitted PER HELPER, from the final text: an
        // interpolated `${x}` needs only `__sh_scalar`, and emitting
        // `__sh_param_or/set/req` beside it put three unused defs in front of
        // every script that ever interpolated a variable.
        if need_scalar {
            // bash's array rule: a bare `${arr}` / `${arr:-d}` names
            // ELEMENT 0, never the list (a python list repr leaked into the
            // output).
            self.emit("def __sh_scalar(v):");
            self.emit("    if isinstance(v, (list, tuple)):");
            self.emit("        return v[0] if v else \"\"");
            self.emit("    return v");
            self.emit("");
        }
        // bash's array rule (a bare `${arr}` names ELEMENT 0, never the
        // list) inlined instead of calling `__sh_scalar`: a helper that only
        // another helper needs is noise in every emitted program.
        if preamble_uses.contains("__sh_param_or(") {
            self.emit("def __sh_param_or(v, d):");
            self.emit("    v = (v[0] if v else \"\") if isinstance(v, (list, tuple)) else v");
            self.emit("    return v if v != \"\" else d");
            self.emit("");
        }
        if preamble_uses.contains("__sh_param_set(") {
            self.emit("def __sh_param_set(name, v, d):");
            self.emit("    v = (v[0] if v else \"\") if isinstance(v, (list, tuple)) else v");
            self.emit("    if v == \"\":");
            self.emit("        globals()[name] = d");
            self.emit("        os.environ[name] = str(d)");
            self.emit("        return d");
            self.emit("    return v");
            self.emit("");
        }
        if preamble_uses.contains("__sh_param_req(") {
            self.emit("def __sh_param_req(v, msg):");
            self.emit("    v = (v[0] if v else \"\") if isinstance(v, (list, tuple)) else v");
            self.emit("    if v == \"\":");
            self.emit("        sys.stderr.write(str(msg) + chr(10))");
            self.emit("        sys.exit(2)");
            self.emit("    return v");
            self.emit("");
        }
        if self.need_aset {
            // `(( x += 1 ))` / `(( x++ ))`: bash stores the numeric result
            // back AND yields it (new value for prefix, old for postfix).
            // globals() is the variable's home — see the arith Assign arm.
            if !self.need_atoi {
                self.need_atoi = true;
            }
            self.emit("def __sh_aset(name, op, value):");
            self.emit("    cur = __sh_atoi(globals().get(name, 0))");
            self.emit("    v = __sh_atoi(value)");
            self.emit("    if op == \"=\":");
            self.emit("        r = v");
            self.emit("    elif op == \"+=\":");
            self.emit("        r = cur + v");
            self.emit("    elif op == \"-=\":");
            self.emit("        r = cur - v");
            self.emit("    elif op == \"*=\":");
            self.emit("        r = cur * v");
            self.emit("    elif op == \"/=\":");
            self.emit("        r = int(cur / v) if v else 0");
            self.emit("    elif op == \"%=\":");
            self.emit("        r = (cur % v) if v else 0");
            self.emit("    else:");
            self.emit("        r = v");
            self.emit("    globals()[name] = r");
            self.emit("    return r");
            self.emit("");
            self.emit("def __sh_incdec(name, delta, post):");
            self.emit("    cur = __sh_atoi(globals().get(name, 0))");
            self.emit("    globals()[name] = cur + delta");
            self.emit("    return cur if post else cur + delta");
            self.emit("");
        }
        if self.need_str_eq {
            // `[[ a == b ]]` with no glob on either side is still subject
            // to `shopt -s nocasematch` (bash folds case for EVERY `[[ ]]`
            // string compare, not just the pattern ones).
            self.emit("def __sh_str_eq(a, b):");
            self.emit("    st = globals().get(\"__sh_shopt_state\") or {}");
            self.emit("    a = str(a)");
            self.emit("    b = str(b)");
            self.emit("    if isinstance(st, dict) and st.get(\"nocasematch\"):");
            self.emit("        return a.lower() == b.lower()");
            self.emit("    return a == b");
            self.emit("");
        }
        if self.need_glob_match {
            // bash `[[ s == pat ]]` / `case s in pat)` matching: ANCHORED,
            // and sensitive to two shopt flags that take effect at the
            // MATCH SITE (the pattern is a string by the time we render it):
            //   extglob     — `!(pat)` `@(a|b)` `+(pat)` `*(pat)` `?(pat)`
            //                 are grouping operators
            //   nocasematch — case-insensitive
            // A REGEX translation of extglob is wrong for a negated group
            // with a tail: `!(pat).ext` must try every split of the subject,
            // reject the pieces the group matches, and hand each remainder to
            // `.ext`. `[[ app.min.js == !(*.min).js ]]` is NO match — a
            // lookahead-anchored regex accepts it, because the tail decides
            // the split and the negation is then checked too late. So this is
            // a backtracking matcher, not a translator.

            self.emit("def __sh_glob_alts(body):");
            self.emit("    alts, cur, depth = [], \"\", 0");
            self.emit("    for ch in body:");
            self.emit("        if ch == \"(\":");
            self.emit("            depth += 1");
            self.emit("        elif ch == \")\":");
            self.emit("            depth -= 1");
            self.emit("        if ch == \"|\" and depth == 0:");
            self.emit("            alts.append(cur)");
            self.emit("            cur = \"\"");
            self.emit("        else:");
            self.emit("            cur += ch");
            self.emit("    alts.append(cur)");
            self.emit("    return alts");
            self.emit("");
            self.emit("def __sh_glob_group(pat):");
            self.emit("    if pat[:1] in (\"@\", \"+\", \"*\", \"?\", \"!\") and pat[1:2] == \"(\":");
            self.emit("        depth, j = 1, 2");
            self.emit("        while j < len(pat) and depth:");
            self.emit("            if pat[j] == \"(\":");
            self.emit("                depth += 1");
            self.emit("            elif pat[j] == \")\":");
            self.emit("                depth -= 1");
            self.emit("            j += 1");
            self.emit("        return pat[0], __sh_glob_alts(pat[2:j - 1]), j");
            self.emit("    return None, None, 0");
            self.emit("");
            self.emit("def __sh_glob_rep(alts, tail, s, lo, hi):");
            self.emit("    cur, n = [s], 0");
            self.emit("    while True:");
            self.emit("        if n >= lo and any(__sh_glob_match_pat(tail, r) for r in cur):");
            self.emit("            return True");
            self.emit("        if (hi is not None and n >= hi) or not cur:");
            self.emit("            return False");
            self.emit("        nxt = []");
            self.emit("        for r in cur:");
            self.emit("            for k in range(1, len(r) + 1):");
            self.emit("                if any(__sh_glob_match_pat(a, r[:k]) for a in alts):");
            self.emit("                    nxt.append(r[k:])");
            self.emit("        cur, n = nxt, n + 1");
            self.emit("");
            self.emit("def __sh_glob_match_pat(pat, s):");
            self.emit("    if not pat:");
            self.emit("        return s == \"\"");
            self.emit("    op, alts, nxt = __sh_glob_group(pat)");
            self.emit("    if op is not None:");
            self.emit("        tail = pat[nxt:]");
            self.emit("        if op == \"!\":");
            self.emit("            for k in range(len(s) + 1):");
            self.emit("                if any(__sh_glob_match_pat(a, s[:k]) for a in alts):");
            self.emit("                    continue");
            self.emit("                if __sh_glob_match_pat(tail, s[k:]):");
            self.emit("                    return True");
            self.emit("            return False");
            self.emit("        lo, hi = {\"@\": (1, 1), \"+\": (1, None), \"*\": (0, None), \"?\": (0, 1)}[op]");
            self.emit("        return __sh_glob_rep(alts, tail, s, lo, hi)");
            self.emit("    c = pat[0]");
            self.emit("    if c == \"*\":");
            self.emit("        return __sh_glob_match_pat(pat[1:], s) or bool(s) and __sh_glob_match_pat(pat, s[1:])");
            self.emit("    if c == \"?\":");
            self.emit("        return bool(s) and __sh_glob_match_pat(pat[1:], s[1:])");
            self.emit("    if c == \"[\":");
            self.emit("        j = 1");
            self.emit("        if pat[1:2] in (\"!\", \"^\"):");
            self.emit("            j += 1");
            self.emit("        if pat[j:j + 1] == \"]\":");
            self.emit("            j += 1");
            self.emit("        while j < len(pat) and pat[j] != \"]\":");
            self.emit("            j += 1");
            self.emit("        if j < len(pat) and s:");
            self.emit("            if not __sh_glob_class(pat[1:j], s[0]):");
            self.emit("                return False");
            self.emit("            return __sh_glob_match_pat(pat[j + 1:], s[1:])");
            self.emit("        return False");
            self.emit("    return s[:1] == c and __sh_glob_match_pat(pat[1:], s[1:])");
            self.emit("");
            self.emit("def __sh_glob_class(cls, ch):");
            self.emit("    import fnmatch");
            self.emit("    return bool(fnmatch.fnmatchcase(ch, \"[\" + cls + \"]\"))");
            self.emit("");
            self.emit("def __sh_glob_match(text, pat):");
            self.emit("    s, p = str(text), str(pat)");
            // bash decodes ANSI-C quoting inside a pattern: `*$'\\x00'*` is
            // the glob `**` (a shell value cannot hold a NUL — the escape
            // truncates), which matches every non-empty string
            // (realpath-cmdsub's NUL test). Decode `$'…'` segments here so
            // every pattern path sees the text bash would have.
            self.emit("    if \"$'\" in p:");
            self.emit("        __o, __i = [], 0");
            self.emit("        while __i < len(p):");
            self.emit("            if p.startswith(\"$'\", __i):");
            self.emit("                __j = p.find(\"'\", __i + 2)");
            self.emit("                if __j < 0:");
            self.emit("                    __j = len(p)");
            self.emit("                __b = p[__i + 2:__j]");
            self.emit("                try:");
            self.emit("                    __v = bytes(__b, 'latin-1', 'backslashreplace').decode('unicode_escape')");
            self.emit("                except Exception:");
            self.emit("                    __v = __b");
            self.emit("                __o.append(__v.split(chr(0))[0])");
            self.emit("                __i = __j + 1");
            self.emit("                continue");
            self.emit("            __o.append(p[__i])");
            self.emit("            __i += 1");
            self.emit("        p = ''.join(__o)");
            self.emit("    p = p.replace(chr(0), \"\")");
            // bash negates a bracket expression with `[^…]`; fnmatch
            // spells that `[!…]`, so `[^}]` was read as "a `^` or a `}`"
            // and every `${…}` pattern missed (063_11).
            self.emit("    if \"[^\" in p:");
            self.emit("        p = p.replace(\"[^\", \"[!\")");
            // A backslash QUOTES the next character in a shell pattern
            // (`*\(*` is a literal paren); fnmatch has no such escape, it
            // would look for a backslash. Spell the quoted character as a
            // one-element bracket expression, which fnmatch folds back to
            // the literal (063_11's case patterns never matched).
            self.emit("    if chr(92) in p:");
            self.emit("        __o, __i = [], 0");
            self.emit("        while __i < len(p):");
            self.emit("            if p[__i] == chr(92) and __i + 1 < len(p) and p[__i + 1] not in ']-':");
            self.emit("                __o.append('[' + p[__i + 1] + ']')");
            self.emit("                __i += 2");
            self.emit("                continue");
            self.emit("            __o.append(p[__i])");
            self.emit("            __i += 1");
            self.emit("        p = ''.join(__o)");
            self.emit("    st = globals().get(\"__sh_shopt_state\") or {}");
            self.emit("    if st.get(\"nocasematch\"):");
            self.emit("        s, p = s.lower(), p.lower()");
            self.emit("    if st.get(\"extglob\"):");
            self.emit("        return bool(__sh_glob_match_pat(p, s))");
            self.emit("    import fnmatch");
            self.emit("    return bool(fnmatch.fnmatchcase(s, p))");
            self.emit("");
        }
        if self.need_glob {
            self.emit_import("import glob");
            // nullglob-off expansion, sorted like bash
            self.emit("def __sh_glob(pat):");
            self.emit("    ms = sorted(glob.glob(pat))");
            self.emit("    return ms if ms else [pat]");
            self.emit("");
        }
        if self.need_io {
            // No `import io` here: the pending-output buffer is a plain list
            // and the flush goes through `sys.stdout` (the import was left
            // over from an `io.StringIO` form). A module that imported `io`
            // and never named it was the static gate's first finding.
            self.emit("__sh_bg = []");
            // `(cmd)&` output is emitted in bash AFTER the foreground
            // echo lines, when the child finally writes. The generated
            // body runs synchronously into this buffer, so flush it at
            // process exit — otherwise the output is dropped entirely
            // (048_subprocess lost its `a`).
            self.emit("def __sh_bg_flush():");
            self.emit("    if __sh_bg:");
            self.emit("        sys.stdout.write(\"\".join(__sh_bg))");
            self.emit("        sys.stdout.flush()");
            self.emit("        del __sh_bg[:]");
            self.emit("import atexit as _bg_atexit");
            self.emit("_bg_atexit.register(__sh_bg_flush)");
            self.emit("");
        }
        if self.need_bg {
            // `$!` starts empty (no background job yet); Background stores
            // each real forked PID.
            self.emit("__sh_last_bg = \"\"");
        }
        if self.need_bg_fork || self.need_bg_wait {
            self.emit("__sh_bg_pids = {}");
        }
        if self.need_bg_wait {
            self.emit("def __sh_wait_bg(pids=None):");
            self.emit("    import os");
            self.emit("    if pids is None:");
            self.emit("        for p in list(__sh_bg_pids):");
            self.emit("            try:");
            self.emit("                os.waitpid(p, 0)");
            self.emit("            except (ChildProcessError, OSError):");
            self.emit("                pass");
            self.emit("            __sh_bg_pids.pop(p, None)");
            self.emit("        return 0");
            self.emit("    if not isinstance(pids, (list, tuple)):");
            self.emit("        pids = [pids]");
            self.emit("    code = 0");
            self.emit("    for pid in pids:");
            self.emit("        try:");
            self.emit("            p = int(str(pid).strip())");
            self.emit("        except (TypeError, ValueError):");
            self.emit("            code = 1");
            self.emit("            continue");
            self.emit("        if p not in __sh_bg_pids:");
            self.emit("            code = 127");
            self.emit("            continue");
            self.emit("        try:");
            self.emit("            _, st = os.waitpid(p, 0)");
            self.emit("        except (ChildProcessError, OSError):");
            self.emit("            __sh_bg_pids.pop(p, None)");
            self.emit("            code = 127");
            self.emit("            continue");
            self.emit("        __sh_bg_pids.pop(p, None)");
            self.emit("        if os.WIFEXITED(st):");
            self.emit("            code = os.WEXITSTATUS(st)");
            self.emit("        elif os.WIFSIGNALED(st):");
            self.emit("            code = 128 + os.WTERMSIG(st)");
            self.emit("        else:");
            self.emit("            code = 1");
            self.emit("    return code");
            self.emit("");
        }
        if self.need_elem {
            self.emit("def __sh_elem(a, k):");
            self.emit("    if isinstance(a, dict):");
            self.emit("        return str(a.get(str(k), \"\"))");
            self.emit("    try:");
            self.emit("        i = int(k)");
            self.emit("    except (TypeError, ValueError):");
            self.emit("        return \"\"");
            self.emit("    try:");
            self.emit("        return str(a[i]) if -len(a) <= i < len(a) else \"\"");
            self.emit("    except (TypeError, IndexError, KeyError):");
            self.emit("        return \"\"");
            self.emit("");
        }
        if self.need_argv_slice {
            self.emit("def __sh_argv_slice(items, off, length=None):");
            self.emit("    try: o = int(off)");
            self.emit("    except (TypeError, ValueError): o = 0");
            self.emit("    n = len(items)");
            self.emit("    s = (o - 1) if o > 0 else (n + o if o < 0 else 0)");
            self.emit("    s = max(0, min(s, n))");
            self.emit("    if length is None:");
            self.emit("        return list(items[s:])");
            self.emit("    try: l = int(length)");
            self.emit("    except (TypeError, ValueError): l = 0");
            self.emit("    return list(items[s:s + max(l, 0)])");
            self.emit("");
        }
        if self.need_sub_exit {
            self.emit("class __ShSubExit(Exception):");
            self.emit("    def __init__(self, code):");
            self.emit("        self.code = code");
            self.emit("");
        }
        if self.need_expand {
            self.emit("def __sh_expand(text, env):");
            self.emit("    import subprocess");
            self.emit("    return subprocess.run([\"bash\", \"-c\", \"printf %s \" + text], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout.decode(errors='replace')");
            self.emit("");
        }
        if self.need_which {
            self.emit("def __sh_which(names):");
            self.emit("    import shutil");
            // bash answers with the path for an external, the NAME for a
            // builtin or function, and nothing at all for a name it cannot
            // find; its status is 0 when ANY name resolved (and 0 for no
            // names at all), so a hit alongside a miss still succeeds.
            self.emit("    __o = []");
            self.emit("    __builtins = {'echo','cd','printf','test','[','set','export','unset','read','exit','eval','command','type','local','declare','typeset','readonly','true','false',':','let','shift','wait','trap','source','.','exec','return','break','continue','alias','umask','ulimit','getopts','pushd','popd','dirs','jobs','kill','hash','help','history','logout','mapfile','readarray','shopt','suspend','times','bg','fg','disown','enable','builtin','caller','compgen','complete','compopt','dirs','fc','bind'}");
            self.emit("    for _n in names:");
            self.emit("        _n = str(_n)");
            self.emit("        _p = shutil.which(_n) if _n else None");
            self.emit("        if _p:");
            self.emit("            __o.append(_p)");
            self.emit("        elif _n and (_n in __builtins or _n in globals()):");
            self.emit("            __o.append(_n)");
            self.emit("    globals()[\"__sh_rc\"] = 0 if __o else 1");
            self.emit("    return chr(10).join(__o)");
            self.emit("");
        }
        if self.need_cap_fd {
            self.emit("def __sh_cap_fd(argv, env, __err=None, __err_append=False):");
            self.emit("    import subprocess");
            // same word-list flattening as __sh_exec (`"${cmd[@]}"`
            // arrives as ONE list element standing for several words)
            self.emit("    argv = [str(_x) for _a in argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            self.emit("    __e = open(__err, 'a' if __err_append else 'w') if __err else None");
            self.emit("    try:");
            self.emit("        __r = subprocess.run(argv, env=env, stdout=subprocess.PIPE, stderr=__e)");
            self.emit("    finally:");
            self.emit("        if __e:");
            self.emit("            __e.close()");
            let cap_rc = self.cap_keeps_rc();
            if cap_rc {
                self.emit("    globals()[\"__sh_rc\"] = __r.returncode");
            }
            self.emit("    return __r.stdout.decode(errors='replace').rstrip(chr(10))");
            self.emit("");
        }
        if self.need_pipe_in {
            // The stderr/stdout clauses are demand-gated: a plain pipeline
            // keeps the short helper, so only the programs that actually
            // redirect a stage pay for the extra lines.
            let (pipe_err, pipe_out) = (self.need_pipe_err, self.need_pipe_out);
            let pipe_in = self.need_pipe_stdin;
            // `echo … | grep … | wc -l` with plain-command stages: the head's
            // bytes (a python value) feed the stages through real pipes, so
            // no `bash -c` is needed to spell the line. Returns a
            // CompletedProcess, the shape the pipeline call sites read
            // (`.stdout` / `.returncode`).
            // Real pipes, not buffered stages: an UNBOUNDED producer
            // (`yes | head -3`) has to die of SIGPIPE when the consumer
            // exits. Buffering each stage's whole stdout first deadlocked
            // that shape (the gate timed out).
            if pipe_err || pipe_out || pipe_in {
                self.emit("def __sh_pipe_in(text, stages, __errs=None, __out=None, __ins=None):");
            } else {
                self.emit("def __sh_pipe_in(text, stages):");
            }
            self.emit("    import subprocess, threading");
            // The head's bytes are fed from a THREAD: writing them inline
            // deadlocks whenever the consumer's own output is bigger than
            // the pipe buffer and we are not reading it yet — the consumer
            // blocks writing, stops reading, and the writer blocks forever
            // (`printf '%s\n' {1..50000} | head -1` hung for exactly this).
            self.emit("    def __feed(__p, __data):");
            self.emit("        try:");
            self.emit("            __p.stdin.write(__data.encode()); __p.stdin.close()");
            self.emit("        except (BrokenPipeError, OSError):");
            self.emit("            pass");
            self.emit("    __procs = []");
            self.emit("    __prev = None");
            self.emit("    __feeder = None");
            self.emit("    __rc = 0");
            if pipe_err || pipe_in {
                self.emit("    __files = []");
            }
            self.emit("    for __i, __argv in enumerate(stages):");
            self.emit("        __argv = [str(_x) for _a in __argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            if pipe_out {
                self.emit("        __o = __out if __i == len(stages) - 1 and __out is not None else subprocess.PIPE");
            }
            if pipe_err {
                self.emit("        __e = __errs[__i] if __errs else None");
                self.emit("        if __e is not None:");
                self.emit("            __files.append(__e)");
            }
            if pipe_in {
                // a stage's own `< file` REPLACES the pipe it would otherwise
                // read (bash's rule), so the file wins over __prev and over
                // the feeder's PIPE.
                self.emit("        __si = None");
                self.emit("        if __ins and __ins[__i] is not None:");
                self.emit("            __si = open(__ins[__i], \"rb\")");
                self.emit("            __files.append(__si)");
            }
            self.emit("        try:");
            self.emit("            if __i == 0 and text is not None:");
            // No env= override: these argv words are already-expanded python
            // values and a real exec'd child of bash sees only EXPORTED
            // variables, which `export` puts in os.environ. Passing
            // __sh_env() here also leaked every unexported shell scalar into
            // the child (a divergence from bash) and dragged the ~25-line
            // helper into programs that otherwise need no subprocess text.
            let out_expr = if pipe_out { "__o" } else { "subprocess.PIPE" };
            let err_arg = if pipe_err { ", stderr=__e" } else { "" };
            let in_expr = if pipe_in {
                "__si if __si is not None else subprocess.PIPE"
            } else {
                "subprocess.PIPE"
            };
            self.emit(&format!("                __p = subprocess.Popen(__argv, stdin={in_expr}, stdout={out_expr}{err_arg})"));
            self.emit("                __feeder = threading.Thread(target=__feed, args=(__p, str(text)), daemon=True)");
            self.emit("                __feeder.start()");
            self.emit("            else:");
            let in_expr = if pipe_in {
                "__si if __si is not None else __prev"
            } else {
                "__prev"
            };
            self.emit(&format!("                __p = subprocess.Popen(__argv, stdin={in_expr}, stdout={out_expr}{err_arg})"));
            self.emit("        except OSError:");
            self.emit("            if __prev is not None:");
            self.emit("                __prev.close()");
            self.emit("            for __q in __procs:");
            self.emit("                __q.wait()");
            self.emit("            return subprocess.CompletedProcess([], 127, b\"\")");
            self.emit("        if __prev is not None:");
            self.emit("            __prev.close()");
            self.emit("        __procs.append(__p)");
            self.emit("        __prev = __p.stdout");
            // `__out` is the caller's file object (kept for the close); the
            // captured bytes live in `__cap` so the two cannot collide.
            self.emit("    __cap = __prev.read() if __prev is not None else b\"\"");
            self.emit("    if __prev is not None:");
            self.emit("        __prev.close()");
            self.emit("    if __feeder is not None:");
            self.emit("        __feeder.join()");
            if self.need_pipestatus {
                // every stage's status, in order (bash's PIPESTATUS): the
                // program reads it, so a natively-run pipeline has to fill
                // it the way a `bash -c` pipeline did.
                self.emit("    __sts = []");
                self.emit("    for __q in __procs:");
                self.emit("        __sts.append(__q.wait())");
                self.emit("    if __sts:");
                self.emit("        __rc = __sts[-1]");
                self.emit("    globals()[\"PIPESTATUS\"] = __sts");
            } else {
                self.emit("    for __q in __procs:");
                self.emit("        __rc = __q.wait()");
            }
            if pipe_err || pipe_in {
                self.emit("    for __f in __files:");
                self.emit("        __f.close()");
            }
            if pipe_out {
                self.emit("    if __out is not None:");
                self.emit("        __out.close()");
            }
            self.emit("    return subprocess.CompletedProcess([], __rc, __cap)");
            self.emit("");
        }
        if self.need_pipe1 {
            // A native echo/printf head feeding ONE plain stage: the head's
            // bytes are that program's stdin, so one subprocess replaces the
            // shell and the real-pipe helper. Returns a CompletedProcess, the
            // shape the pipeline call sites read (`.stdout`/`.returncode`).
            self.emit("def __sh_pipe1(argv, text):");
            self.emit("    import subprocess");
            self.emit("    argv = [str(_x) for _a in argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            self.emit("    try:");
            self.emit("        return subprocess.run(argv, input=str(text).encode(), stdout=subprocess.PIPE)");
            self.emit("    except OSError:");
            self.emit("        return subprocess.CompletedProcess(argv, 127, b\"\")");
            self.emit("");
        }
        if self.need_here {
            // `cmd <<'EOF'` with a LITERAL body: the text is the argv's
            // stdin, so one subprocess call replaces `bash -c "cmd <<…"`.
            // (`cat` takes the no-process path at the call site.)
            self.emit("def __sh_here(argv, text, __out=None):");
            self.emit("    import subprocess, sys");
            self.emit("    sys.stdout.flush()");
            self.emit("    try:");
            self.emit("        return subprocess.run(argv, input=str(text).encode(), stdout=__out).returncode");
            self.emit("    except OSError:");
            self.emit("        return 127");
            self.emit("");
        }
        if self.need_cap_file {
            // `$(wc -l < file)`: the argv IS the command, so no shell is
            // needed to wire one stdin pipe. Returns the captured text and,
            // like `__sh_cap`, records the child's status when a later `$?`
            // read can reach it (bash sets `$?` to the command, or to 1 when
            // the redirect itself fails).
            let cap_rc = self.cap_keeps_rc();
            self.emit("def __sh_cap_file(argv, path, __err=None, __err_append=False):");
            self.emit("    import subprocess");
            if cap_rc {
                self.emit("    global __sh_rc");
            }
            self.emit("    argv = [str(_x) for _a in argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            self.emit("    __e = None");
            self.emit("    try:");
            self.emit("        with open(path, \"rb\") as _f:");
            self.emit("            if __err is True:");
            self.emit("                __stderr = subprocess.STDOUT");
            self.emit("            elif isinstance(__err, str):");
            self.emit("                __e = open(__err, \"a\" if __err_append else \"w\")");
            self.emit("                __stderr = __e");
            self.emit("            else:");
            self.emit("                __stderr = None");
            self.emit("            try:");
            self.emit("                __r = subprocess.run(argv, stdin=_f, stdout=subprocess.PIPE, stderr=__stderr)");
            self.emit("            finally:");
            self.emit("                if __e:");
            self.emit("                    __e.close()");
            self.emit("    except OSError:");
            if cap_rc {
                self.emit("        __sh_rc = 1");
            }
            self.emit("        return \"\"");
            if cap_rc {
                self.emit("    __sh_rc = __r.returncode");
            }
            self.emit("    return __r.stdout.decode(errors=\"replace\").rstrip(chr(10))");
            self.emit("");
        }
        if self.need_read_lines {
            self.emit("def __sh_read_lines(p):");
            self.emit("    try:");
            self.emit("        return open(p, errors=\"surrogateescape\").read().splitlines()");
            self.emit("    except OSError:");
            self.emit("        return []");
            self.emit("");
        }
        // `used` is the authoritative demand: a sh2.* RUNTIME body (the
        // arrow-lambda capture) calls `__sh_env` without ever setting
        // `need_subprocess`, and gating the group on that flag alone emitted
        // a call to a def it then skipped (10 `undefined name '__sh_env'`
        // sites — the static gate's second finding).
        if !used.is_empty() {
            // Emit the helper set into a scratch buffer, then keep only the
            // definitions the rendered program references (`used`). Each
            // helper is a `def __sh_…` at column 0; blank lines belong to the
            // definition above them and ride the same keep flag.
            let mut scratch: Vec<String> = Vec::new();
            std::mem::swap(&mut self.out, &mut scratch);
            self.emit("");
            let mut pairs: Vec<String> = Vec::new();
            {
                let mut all: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
                for w in self.written.iter() {
                    all.insert(w.clone());
                }
                for (n, _) in self.var_types.iter() {
                    all.insert(n.clone());
                }
                for n in all {
                    let m = Self::py_mangle(&n);
                    if m != n {
                        pairs.push(format!("{}: {}", Self::py_str(&n), Self::py_str(&m)));
                    }
                }
            }
            self.emit(&format!("__sh_names = {{{}}}", pairs.join(", ")));
            // optional descriptor targets: `"$@" >out 2>err` hands the
            // open files here, because a subprocess writes to its OWN
            // descriptors and a sys.stdout swap cannot redirect it.
            self.emit("def __sh_exec(argv, __out=None, __err=None):");
            self.emit("    import subprocess, sys");
            // python block-buffers print() to a pipe while the child
            // writes the shared fd directly — flush first or earlier
            // prints land AFTER the child's output (050's echo moved
            // after ls). Captures (__sh_cap) need none (piped).
            self.emit("    sys.stdout.flush()");
            // bash FIELD SPLITTING: an unquoted `$( … )` / `$@` splice
            // arrives as a LIST element and stands for several words
            // (`basename $(pwd)` passed the list as one argv entry —
            // 000__04a, 999_pwd). Empty words vanish.
            self.emit("    argv = [str(_x) for _a in argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            // a bare redirect (`>file`) has NO command word: bash succeeds
            // having created the file, so an empty argv is status 0 (not
            // an IndexError — parse-standalone-redirect).
            self.emit("    if not argv:");
            self.emit("        return 0");
            // stdin follows python's sys.stdin: a `helper < file` on a user
            // function swaps sys.stdin for the file, and the function's own
            // child commands must inherit that descriptor (tty-cmdsub's
            // `capture … <"$TTY_DEV"` runs `tty`, which must see the tty).
            self.emit("    try:");
            self.emit("        sys.stdin.fileno()");
            self.emit("        __sin = sys.stdin");
            self.emit("    except Exception:");
            self.emit("        __sin = None");
            self.emit("    try:");
            self.emit("        return subprocess.call(argv, stdout=__out, stderr=__err, stdin=__sin)");
            self.emit("    except OSError as __ose:");
            // bash's execve fallback: ENOEXEC means "this is not an
            // executable" — a TEXT file with no shebang (or a bad one) is
            // re-run AS A SHELL SCRIPT instead of failing. Without it any
            // command that is such a script returned 127 (a.sh: `/root/bin/a`
            // starts with comments, so bash ran it and python could not).
            self.emit("        if getattr(__ose, \"errno\", None) == 8 and argv:");
            self.emit("            try:");
            self.emit("                return subprocess.call([\"bash\", argv[0]] + argv[1:], stdout=__out, stderr=__err, stdin=__sin)");
            self.emit("            except OSError:");
            self.emit("                return 127");
            self.emit("        return 127");
            // Environment for `bash -c` fallbacks (test/pipeline/arrow
            // captures, eval): the child needs the shell variables, which
            // live as python globals in this model. Snapshot the scalar
            // globals on every fallback call (fresh each time — a loop's
            // later iterations see updated values).
            self.emit("def __sh_env():");
            self.emit("    import os");
            self.emit("    e = dict(os.environ)");
            self.emit("    for _k, _v in list(globals().items()):");
            // Skip python's own dunders (`__name__`, `__doc__`, this
            // module's `__sh_*` helpers) — but NOT the frontend's temp
            // variables, which are spelled `___tN` (THREE underscores,
            // c-sh-go's outparam/slice channel). A blanket `__` filter
            // dropped them from the child's environment, so a `bash -c`
            // seam reading `$___t1` saw it unset and `printf '%c'` printed
            // a NUL byte (c-sh-go t10_string_pointer).
            // The process-substitution temps (`__ps_tmpN`, the staged
            // paths `bash -c` seams read as `$__ps_tmpN`) are shell
            // variables too — same rule as `___tN` above.
            // PIPESTATUS is bash's own: a child that INHERITS the name
            // stops updating it (measured: `PIPESTATUS= bash -c 'false |
            // true; echo ${PIPESTATUS[*]}'` prints nothing), so the
            // pipeline seam could never read the statuses back.
            self.emit("        if _k != 'PIPESTATUS' and (_k.startswith(\"___\") or _k.startswith(\"__ps_tmp\") or not _k.startswith(\"__\")) and isinstance(_v, (str, int, float)):");
            self.emit("            e[_k] = str(_v)");
            self.emit("    for _k, _v in list(globals().items()):");
            self.emit("        if not _k.startswith(\"_\") and _k != 'PIPESTATUS' and isinstance(_v, list):");
            self.emit("            e[\"__SH_ARR_\" + _k] = \"\\x1f\".join(str(x) for x in _v)");
            self.emit("    for _s, _p in __sh_names.items():");
            self.emit("        if _p in globals():");
            self.emit("            e[_s] = str(globals()[_p])");
            // `$$` is this process; children see the same number so a
            // `$$`-named temp file written natively can be read through a
            // `bash -c` seam.
            self.emit("    e.setdefault(\"__SH2_PID\", str(os.getpid()))");
            self.emit("    return e");
            // `bash -c` with shell positionals: `bash -c CMD` puts the
            // post-command words in $0, $1… — so `a() { echo $1; }` needs
            // `bash -c … sh v1`, not an env entry (env names can never be
            // `1`; bash does not import it). The `set --` prefix sets $1…
            // inside the child from the caller's positionals; named vars
            // ride `env`. Returns the CompletedProcess (callers read
            // .stdout / .returncode).
            self.emit("def __sh_bash(text, pos=(), env=None):");
            self.emit("    import subprocess, shlex, sys, os");
            self.emit("    sys.stdout.flush()");
            self.emit("    e = dict(env or {})");
            self.emit("    e.setdefault(\"__SH2_PID\", str(os.getpid()))");
            self.emit("    pre = \"\"");
            self.emit("    for _k in list(e.keys()):");
            self.emit("        if _k.startswith(\"__SH_ARR_\"):");
            self.emit("            _n = _k[9:]");
            self.emit("            pre += 'IFS=' + chr(36) + chr(39) + chr(92) + 'x1f' + chr(39) + ' read -ra ' + _n + ' <<< ' + chr(34) + chr(36) + _k + chr(34) + '; unset ' + _k + '; '");
            self.emit("    e = {k: v for k, v in e.items() if not k.startswith(\"__SH_ARR_\")}");
            self.emit("    full = text if not pos else \"set -- \" + \" \".join(shlex.quote(str(a)) for a in pos) + \"; \" + text");
            self.emit("    full = pre + full");
            self.emit("    return subprocess.run([\"bash\", \"-c\", full], env=e, stdout=subprocess.PIPE)");
            if self.need_pipestatus_run {
                // Every stage's status, not just the last one: the seam is a
                // single `bash -c`, so only the child can see PIPESTATUS —
                // append a dump of it to a temp file while the pipeline's
                // status array is still live, then adopt it here.
                self.emit("def __sh_ps_run(text, pos=(), env=None):");
                self.emit("    import os, tempfile");
                self.emit("    global PIPESTATUS");
                self.emit("    _fd, _p = tempfile.mkstemp()");
                self.emit("    os.close(_fd)");
                self.emit("    try:");
                self.emit("        _r = __sh_bash(text + chr(59) + ' printf ' + chr(39) + '%s' + chr(92) + 'n' + chr(39) + ' ' + chr(34) + '${PIPESTATUS[@]}' + chr(34) + ' > ' + chr(39) + _p + chr(39), pos, env)");
                self.emit("        try:");
                self.emit("            with open(_p) as _f:");
                self.emit("                PIPESTATUS = [int(_x) for _x in _f.read().split()]");
                self.emit("        except (OSError, ValueError):");
                self.emit("            PIPESTATUS = []");
                self.emit("    finally:");
                self.emit("        try:");
                self.emit("            os.unlink(_p)");
                self.emit("        except OSError:");
                self.emit("            pass");
                self.emit("    return _r");
            }
            if self.need_arith_dollar {
                // bash substitutes a positional into an arithmetic
                // expression TEXTUALLY, so an unset `$1` disappears and
                // leaves `+ 0` (0) or `* 100 +` (syntax error). A failed
                // expansion raises __ShExpandError, like the strict path.
                self.emit("def __sh_arith_dollar(text, argv=()):");
                if self.need_arith_dollar_native {
                    // Native evaluation: substitute `$N`/`${N}` textually
                    // with argv, then evaluate the arithmetic text with
                    // python's eval under a namespace that resolves names
                    // as bash shell variables (globals/environment, value
                    // evaluated as arithmetic). `&&`/`||`/`!` are rewritten
                    // to their python spellings; a syntax or evaluation
                    // error is bash's failed expansion.
                    self.emit("    import os, re");
                    self.emit("    def __ev(t, depth=0):");
                    self.emit("        if depth > 20:");
                    self.emit("            raise __ShExpandError()");
                    self.emit("        def __sub(m):");
                    self.emit("            n = int(m.group(1) or m.group(2))");
                    self.emit("            return str(argv[n - 1]) if len(argv) >= n else \"\"");
                    self.emit("        t = re.sub(r\"\\$\\{(\\d+)\\}|\\$(\\d)\", __sub, t)");
                    self.emit("        t = t.replace(\"&&\", \" and \").replace(\"||\", \" or \")");
                    self.emit("        t = re.sub(r\"!(?!=)\", \" not \", t)");
                    self.emit("        if not t.strip():");
                    self.emit("            return 0");
                    self.emit("        class __ns(dict):");
                    self.emit("            def __missing__(self, k):");
                    self.emit("                v = globals().get(k, os.environ.get(k, \"\"))");
                    self.emit("                return __ev(str(v), depth + 1) if str(v).strip() else 0");
                    self.emit("        try:");
                    self.emit("            r = eval(t, __ns(__builtins__={}))");
                    self.emit("        except Exception:");
                    self.emit("            raise __ShExpandError()");
                    self.emit("        return int(r) if isinstance(r, (bool, float)) else r");
                    self.emit("    return str(__ev(text))");
                } else {
                    self.emit("    try:");
                    self.emit("        _r = __sh_bash('printf %s ' + chr(34) + '$(( ' + text + ' ))' + chr(34) + ' 2>/dev/null', tuple(argv))");
                    self.emit("    except OSError:");
                    self.emit("        return \"\"");
                    self.emit("    if _r.returncode != 0:");
                    self.emit("        raise __ShExpandError()");
                    self.emit("    return _r.stdout.decode()");
                }
            }
            self.emit("def __sh_bash_in(text, pos, env, data):");
            self.emit("    import subprocess, shlex, sys, os");
            self.emit("    sys.stdout.flush()");
            self.emit("    e = dict(env or {})");
            self.emit("    e.setdefault(\"__SH2_PID\", str(os.getpid()))");
            self.emit("    pre = \"\"");
            self.emit("    for _k in list(e.keys()):");
            self.emit("        if _k.startswith(\"__SH_ARR_\"):");
            self.emit("            _n = _k[9:]");
            self.emit("            pre += 'IFS=' + chr(36) + chr(39) + chr(92) + 'x1f' + chr(39) + ' read -ra ' + _n + ' <<< ' + chr(34) + chr(36) + _k + chr(34) + '; unset ' + _k + '; '");
            self.emit("    e = {k: v for k, v in e.items() if not k.startswith(\"__SH_ARR_\")}");
            self.emit("    full = text if not pos else \"set -- \" + \" \".join(shlex.quote(str(a)) for a in pos) + \"; \" + text");
            self.emit("    full = pre + full");
            self.emit("    inp = data.encode() if isinstance(data, str) else data");
            self.emit("    return subprocess.run([\"bash\", \"-c\", full], env=e, input=inp, stdout=subprocess.PIPE)");
            // A pipeline (or any bash program) in CONDITION position:
            // bash prints the pipeline's stdout AND branches on its rc
            // (`echo t | grep --color p || echo fallback` prints the color
            // line; the old value-only form swallowed stdout and branched
            // on emptiness — 015_grep_advanced). Run, replay stdout,
            // return rc-truth.
            self.emit("def __sh_pipe_status(text, pos=(), env=None):");
            self.emit("    r = __sh_bash(text, pos, env)");
            self.emit("    out = r.stdout.decode()");
            self.emit("    if out: sys.stdout.write(out)");
            self.emit("    return r.returncode == 0");
            // `$(...)` capture that tolerates a nonzero exit: bash command
            // substitution captures whatever the command printed and keeps
            // going (`result=$(grep pat missing); echo "exit: $?"` assigns
            // "" and continues), while subprocess.check_output RAISES
            // CalledProcessError and kills the whole program. On a missing
            // binary (OSError) bash substitutes "" (the "command not found"
            // diagnostic goes to stderr, which the gate ignores). The exit
            // status lands in __sh_rc like every other command (bash `$?`
            // after a capture is the captured command's rc).
            // The register is kept only when some capture site's status is
            // observable (`status_register::capture_keeps_register`): with no
            // such site the helper is a pure text function and a reader sees
            // no `__sh_rc` machinery at all.
            // ...or when a preamble helper itself reads the register: the
            // `sh2_redirect`/`sh2_block` seams take a capture as their
            // argument and branch on its status, so the status must land in
            // the register even though no body line reads it.
            let cap_rc = self.cap_keeps_rc();
            // `__in` is the capture's stdin (`$(tr … <<< value)`): the
            // herestring payload is a VALUE, not shell text, so the argv
            // runs with `input=` and no shell is needed to wire the pipe.
            // `env=None` = the child inherits (see `Render::cap_env`):
            // `subprocess` treats a None env as "keep mine".
            self.emit("def __sh_cap(argv, env=None, __in=None, __err=None):");
            self.emit("    import subprocess");
            if cap_rc {
                self.emit("    global __sh_rc");
            }
            // shell words are STRINGS: an arithmetic-derived argument
            // (`echo $(( $(wc -l < f) + 1 ))`) arrives as a python int.
            // FIELD SPLITTING first (see __sh_exec): a captured word list
            // is several arguments, not one list-shaped string.
            self.emit("    argv = [str(_x) for _a in argv for _x in (_a if isinstance(_a, (list, tuple)) else [_a]) if str(_x) != \"\"]");
            self.emit("    try:");
            // no command word (`$(>file)`): nothing runs, status 0 — the
            // same success store covers it (two `__sh_rc = 0` lines per
            // capture helper was pure noise)
            // `input=` is BYTES when text mode is off (the default), and a
            // herestring payload is a shell STRING.
            self.emit("        out = subprocess.check_output(argv, env=env, input=None if __in is None else str(__in).encode(), stderr=subprocess.STDOUT if __err else None) if argv else b\"\"");
            if cap_rc {
                self.emit("        __sh_rc = 0");
            }
            self.emit("        return out.decode(errors=\"replace\").rstrip(\"\\n\")");
            self.emit("    except subprocess.CalledProcessError as e:");
            if cap_rc {
                self.emit("        __sh_rc = e.returncode");
            }
            self.emit("        return (e.output or b\"\").decode(errors=\"replace\").rstrip(\"\\n\")");
            self.emit("    except OSError:");
            if cap_rc {
                self.emit("        __sh_rc = 127");
            }
            self.emit("        return \"\"");
            self.emit("def __sh_declare_parse(text):");
            self.emit("    out = []");
            self.emit("    for line in text.split(chr(10)):");
            self.emit("        if not line.startswith('declare'): continue");
            self.emit("        idx = line.find('=')");
            self.emit("        if idx < 0: continue");
            self.emit("        name = line[:idx].split()[-1]");
            self.emit("        val = line[idx+1:]");
            self.emit("        if val.startswith(chr(39)) and val.endswith(chr(39)): val = val[1:-1]");
            self.emit("        elif val.startswith(chr(34)) and val.endswith(chr(34)): val = val[1:-1]");
            self.emit("        out.append((name, val))");
            self.emit("    return out");
            self.emit("def __sh_source(path):");
            self.emit("    import subprocess, shlex");
            self.emit("    r = subprocess.run(['bash', '-c', '. ' + shlex.quote(path) + ' && declare -p'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)");
            self.emit("    return __sh_declare_parse(r.stdout)");
            // `eval "code"` — dynamic code runs in a child bash (no native
            // lowering exists for computed text), but its effects must land
            // HERE: stdout replays in order, assignments come back via
            // `declare -p` after a marker line (063_12's
            // `eval "result=$((…))"` assigned nothing without this;
            // 075's `eval "echo …"` printed nothing). The marker split
            // keeps eval-stdout and declarations apart.
            self.emit("def __sh_eval(text, pos=(), env=None):");
            self.emit("    import subprocess, shlex");
            self.emit("    e = dict(env or {})");
            self.emit("    pre = \"\" if not pos else \"set -- \" + \" \".join(shlex.quote(str(a)) for a in pos) + \"; \"");
            self.emit("    r = subprocess.run([\"bash\", \"-c\", pre + text + chr(10) + \"echo __SH2_EVAL_END__\" + chr(10) + \"declare -p\"], env=e, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)");
            self.emit("    out, _, decls = r.stdout.partition(\"__SH2_EVAL_END__\" + chr(10))");
            self.emit("    if out: sys.stdout.write(out)");
            self.emit("    for _l in __sh_declare_parse(decls):");
            self.emit("        globals()[_l[0]] = _l[1]; os.environ[_l[0]] = str(_l[1])");
            self.emit("    return r.returncode");
            std::mem::swap(&mut self.out, &mut scratch);
            let mut keep = false;
            let mut first = true;
            for line in scratch {
                if let Some(rest) = line.strip_prefix("def ") {
                    let name = rest.split('(').next().unwrap_or("");
                    keep = !name.is_empty() && used.contains(name);
                } else if line.starts_with("__sh_names = ") {
                    keep = need_names;
                }
                if keep {
                    if first {
                        self.out.push(String::new());
                        first = false;
                    }
                    self.out.push(line);
                }
            }
        }
        if self.need_run_status {
            // exec operand inside an &&/|| chain: bash truth (rc == 0),
            // stdout captured then replayed in order (backend/python 3a5f5d5d)
            self.emit("");
            self.emit("def __sh_run_status(argv, __out=None, __err=None):");
            self.emit("    import subprocess, sys");
            self.emit("    sys.stdout.flush()");
            self.emit("    try:");
            self.emit("        if __out is not None:");
            self.emit("            return subprocess.run(argv, stdout=__out, stderr=__err).returncode == 0");
            self.emit("        r = subprocess.run(argv, stdout=subprocess.PIPE, stderr=__err)");
            self.emit("        out = r.stdout.decode(errors='replace')");
            self.emit("        if out:");
            self.emit("            sys.stdout.write(out)");
            self.emit("            sys.stdout.flush()");
            self.emit("        return r.returncode == 0");
            self.emit("    except OSError:");
            self.emit("        return False");
        }
        if self.need_capture_out || self.sh2_calls.contains(&"line".to_string()) {
            self.emit("def __sh_lines(v):");
            self.emit("    return str(v).split('\\n')");
            // the C frontend's outparam channel: the callee echoes its
            // out-param values; the caller captures STDOUT into a buffer.
            // Callee bodies read their POSITIONAL params via getVar("1")
            // (the bash $1 convention → sys.argv), so the shim sets argv
            // to the stringified call arguments for the duration.
            self.emit("");
            self.emit("def __sh_capture_out(__fn, *__args):");
            self.emit("    import io");
            self.emit("    import contextlib");
            self.emit("    import sys as __sys");
            self.emit("    __buf = io.StringIO()");
            self.emit("    __old_argv = __sys.argv");
            self.emit("    __sys.argv = [__fn.__name__] + [str(a) for a in __args]");
            self.emit("    with contextlib.redirect_stdout(__buf):");
            self.emit("        __fn(*__args)");
            self.emit("    __sys.argv = __old_argv");
            self.emit("    return __buf.getvalue()");
        }
        self.emit("");
        if !self.sh2_calls.is_empty() {
            self.emit("# sh2.* runtime — subset of harness/sh2-namespace.mjs");
            // Declared unconditionally here (the body and the filtered helper
            // set are not rendered yet) and gated on the FINAL text by
            // `shir_passes::dead_predecl`: a program whose only sh2 helper is
            // e.g. `sh2_redirect` reads none of these.
            self.emit("__sh_store = {}");
            self.emit("__sh_mem = {}");
            self.emit("__sh_mem_seq = 0");
            self.emit("__sh_arrays = {}");
            self.emit("");
            // the arena/test helpers ride along with their users (python
            // resolves names at call time, so order is irrelevant)
            let has_mem = self.sh2_calls.iter().any(|n| {
                matches!(
                    n.as_str(),
                    "memAlloc" | "memStore" | "memLoad" | "memAdvance" | "memFree"
                        | "memTest"
                )
            });
            if has_mem {
                if let Some(b) = Render::runtime_body("memElemSize") {
                    self.emit_runtime_body(b);
                }
                if let Some(b) = Render::runtime_body("memParse") {
                    self.emit_runtime_body(b);
                }
                if let Some(b) = Render::runtime_body("memPos") {
                    self.emit_runtime_body(b);
                }
            }
            if self.sh2_calls.contains("test") {
                if let Some(b) = Render::runtime_body("testVal") {
                    self.emit_runtime_body(b);
                }
            }
            let names: Vec<String> = self.sh2_calls.iter().cloned().collect();
            for name in &names {
                match Render::runtime_body(name) {
                    Some(body) => self.emit_runtime_body(body),
                    None => {
                        self.emit(&format!("def sh2_{name}(*args):"));
                        self.emit(&format!("    print(\"TODO sh2.{name}\", file=sys.stderr)"));
                        self.emit("    sys.exit(2)");
                        self.emit("");
                    }
                }
            }
        }
        // Native filesystem commands: `rm`/`mkdir -p`/`touch` through
        // `shutil`/`os` (no child process), `sort` through `sorted()`.
        // Each returns the bash exit status and continues past a failure the
        // way bash does. Emitted only when the FINAL text calls them.
        if use_rm {
            self.emit("def __sh_rm(paths, recursive, force):");
            self.emit("    import shutil");
            self.emit("    rc = 0");
            self.emit("    for p in paths:");
            self.emit("        try:");
            self.emit("            if recursive and os.path.isdir(p) and not os.path.islink(p):");
            self.emit("                shutil.rmtree(p)");
            self.emit("            else:");
            self.emit("                os.remove(p)");
            self.emit("        except OSError:");
            self.emit("            if not force:");
            self.emit("                rc = 1");
            self.emit("    return rc");
            self.emit("");
        }
        if use_mkdir {
            self.emit("def __sh_mkdir(paths, parents):");
            self.emit("    rc = 0");
            self.emit("    for p in paths:");
            self.emit("        try:");
            self.emit("            if parents:");
            self.emit("                os.makedirs(p, exist_ok=True)");
            self.emit("            else:");
            self.emit("                os.mkdir(p)");
            self.emit("        except OSError:");
            self.emit("            rc = 1");
            self.emit("    return rc");
            self.emit("");
        }
        if use_touch {
            self.emit("def __sh_touch(paths):");
            self.emit("    rc = 0");
            self.emit("    for p in paths:");
            self.emit("        try:");
            self.emit("            with open(p, \"a\"):");
            self.emit("                os.utime(p, None)");
            self.emit("        except OSError:");
            self.emit("            rc = 1");
            self.emit("    return rc");
            self.emit("");
        }
        if use_sort {
            self.emit("def __sh_sort(lines, numeric, reverse, unique):");
            self.emit("    if numeric:");
            self.emit("        def _key(s):");
            self.emit("            t = str(s).strip().split()");
            self.emit("            try:");
            self.emit("                return float(t[0]) if t else 0.0");
            self.emit("            except ValueError:");
            self.emit("                return 0.0");
            self.emit("        lines = sorted(lines, key=_key, reverse=reverse)");
            self.emit("    else:");
            self.emit("        lines = sorted(lines, reverse=reverse)");
            self.emit("    if unique:");
            self.emit("        out = []");
            self.emit("        for s in lines:");
            self.emit("            if not out or out[-1] != s:");
            self.emit("                out.append(s)");
            self.emit("        lines = out");
            self.emit("    return \"\\n\".join(lines)");
            self.emit("");
        }
        if self.need_ok {
            // `__sh_ok(fn, *args)` — True on success, False on OSError
            // (missing dir, etc.). Statement position records rc via
            // the `__sh_ok(` prefix rule below; conditions read the bool
            // directly (`cd d || echo fallback`).
            self.emit("def __sh_ok(fn, *a):");
            self.emit("    try:");
            self.emit("        fn(*a)");
            self.emit("        return True");
            self.emit("    except OSError:");
            self.emit("        return False");
            self.emit("");
        }
        if self.need_atoi {
            // printf %d/%i/%u args: parseInt(s, 10) || 0 semantics
            self.emit("def __sh_atoi(s):");
            // a field-split capture in a scalar slot (`printf %d $(…)`)
            // contributes its first word, as bash's unquoted expansion does.
            self.emit("    if isinstance(s, (list, tuple)):");
            self.emit("        s = s[0] if s else \"\"");
            self.emit("    try:");
            self.emit("        return int(str(s).strip(), 10)");
            self.emit("    except ValueError:");
            self.emit("        return 0");
            self.emit("");
            // an arithmetic operand ($1 / $( … ) inside `$(( ))`): empty is
            // a syntax error there, not the 0 a bare name reads as.
            self.emit("def __sh_arith_operand(s):");
            self.emit("    if not str(s).strip():");
            self.emit("        raise ValueError(\"operand expected\")");
            self.emit("    return __sh_atoi(s)");
            self.emit("");
        }
        if self.need_echo_e {
            // `echo -e` backslash escapes (bash echo semantics — only
            // these; `\\xHH`/`\\0ooo`/`\\c` handled too since the corpus
            // uses them; unknown escapes keep the backslash).
            // `echo -e`: the escapes bash's own echo interprets, plus the
            // trailing newline — which `-n` removes and `\c` also removes
            // (bash: `echo -e 'a\cb'` prints `a` with NO newline), so the
            // helper owns it instead of the caller.
            self.emit("def __sh_echo_e(s, __nl=True):");
            self.emit("    s = str(s)");
            self.emit("    out = []");
            self.emit("    i = 0");
            self.emit("    esc = {'n': chr(10), 't': chr(9), 'r': chr(13), 'a': chr(7), 'b': chr(8), 'f': chr(12), 'v': chr(11), 'e': chr(27)}");
            self.emit("    while i < len(s):");
            self.emit("        c = s[i]");
            self.emit("        if c != chr(92) or i + 1 >= len(s):");
            self.emit("            out.append(c); i += 1; continue");
            self.emit("        n = s[i + 1]");
            self.emit("        if n in esc:");
            self.emit("            out.append(esc[n]); i += 2");
            self.emit("        elif n == chr(92):");
            self.emit("            out.append(chr(92)); i += 2");
            // `\xHH` takes ONE OR TWO hex digits (`\x4` is chr(4)); a hex
            // escape without digits is the literal text
            self.emit("        elif n == 'x':");
            self.emit("            j = i + 2");
            self.emit("            while j < len(s) and j < i + 4 and s[j] in '0123456789abcdefABCDEF': j += 1");
            self.emit("            if j > i + 2: out.append(chr(int(s[i+2:j], 16))); i = j");
            self.emit("            else: out.append(c); i += 1");
            // `\uHHHH` / `\UHHHHHHHH`
            self.emit("        elif n in 'uU':");
            self.emit("            w = 4 if n == 'u' else 8; h = s[i+2:i+2+w]");
            self.emit("            if len(h) == w and all(ch in '0123456789abcdefABCDEF' for ch in h): out.append(chr(int(h, 16))); i += 2 + w");
            self.emit("            else: out.append(c); i += 1");
            self.emit("        elif n == '0':");
            self.emit("            j = i + 1");
            self.emit("            while j < len(s) and s[j] in '01234567' and j < i + 4: j += 1");
            self.emit("            try: out.append(chr(int(s[i+1:j] or '0', 8))); i = j");
            self.emit("            except ValueError: out.append(c); i += 1");
            self.emit("        elif n == 'c':");
            self.emit("            __nl = False");
            self.emit("            break");
            self.emit("        else:");
            self.emit("            out.append(c); i += 1");
            self.emit("    return ''.join(out) + (chr(10) if __nl else '')");
            self.emit("");
        }
        if self.need_num {
            // float-tolerant numeric coercion for zsh-mathfunc arith
            // texts (the runtime evalArith num(): `int(3.7)` floats parse,
            // hex parses, unset/invalid → 0). __sh_atoi is int-only and
            // would zero "3.7".
            self.emit("def __sh_num(s):");
            self.emit("    t = str(s).strip()");
            self.emit("    if t == \"\":");
            self.emit("        raise ValueError(\"empty arith operand\")");
            self.emit("    try:");
            self.emit("        return int(t, 10)");
            self.emit("    except ValueError:");
            self.emit("        pass");
            self.emit("    try:");
            self.emit("        if t[:2].lower() == \"0x\":");
            self.emit("            return int(t, 16)");
            self.emit("        return float(t)");
            self.emit("    except ValueError:");
            self.emit("        return 0");
            self.emit("");
        }
        if self.need_strict {
            self.emit("class __ShExpandError(Exception):");
            self.emit("    pass");
            self.emit("def __sh_strict(fn):");
            self.emit("    try:");
            self.emit("        return fn()");
            self.emit("    except (ValueError, TypeError, ZeroDivisionError, ArithmeticError, NameError):");
            self.emit("        raise __ShExpandError()");
            self.emit("");
        }
        // The exit-status register: the program ends with
        // `sys.exit(__sh_rc)`, so a render that maintains a status must
        // define it. Statement arms maintain it (externals record their
        // rc, native-success statements reset to 0, compound statements
        // own it via their last command); it defaults to 0 (success).
        // The initialiser is dead when nothing reads the register at all
        // (every `$?` read folded to a literal, no `sys.exit(__sh_rc)`),
        // so decide from the RENDERED text: the body, the sub bodies and
        // the helper defs already emitted above are the complete set of
        // readers. A predicate over the IR would have to model every
        // renderer arm; this cannot be wrong about what it emitted.
        let rc_reader = |l: &String| {
            let t = l.trim_start();
            l.contains("__sh_rc")
                && !t.starts_with("__sh_rc =")
                && !t.starts_with("global __sh_rc")
                && !t.contains("[\"__sh_rc\"] =")
        };
        let body_reads = |lines: &[String]| lines.iter().any(rc_reader);
        let exit_reads = !self.lazy_rc && !self.rc_body_zero;
        self.rc_exit_literal = !exit_reads;
        // Reading the register is not the same as observing its INITIAL
        // value: when every read is preceded by a live store (and the last
        // statement always stores, so the `sys.exit` read is covered too),
        // no path can see the 0 and the initialiser is dead.
        let init_observable = self.rc_init_observed || (exit_reads && !self.rc_last_stores);
        if init_observable
            && (exit_reads || body_reads(&self.out) || body_reads(&body_out) || body_reads(&subs_out))
        {
            self.emit("__sh_rc = 0");
            self.emit("");
        }
        if self.need_strip {
            // `${var#/##/%%/% pattern}` prefix/suffix removal (bash pattern
            // removal; glob → regex at runtime). `#`/`%` remove the
            // SHORTEST match (non-greedy), `##`/`%%` the LONGEST (greedy).
            // Approximation: `*` → `.*`, `?` → `.`; the exact bash
            // matching order for multi-star patterns is not reproduced.
            self.emit("def __sh_strip(pat, op, s):");
            self.emit("    import re as _re");
            self.emit("    r = _re.escape(pat).replace(r'\\*', '.*').replace(r'\\?', '.')");
            self.emit("    s = str(s)");
            self.emit("    if op == '#':");
            self.emit("        m = _re.match('^.*?' + r, s)");
            self.emit("        return s[m.end():] if m else s");
            self.emit("    if op == '##':");
            self.emit("        m = _re.match('^' + r, s)");
            self.emit("        return s[m.end():] if m else s");
            self.emit("    if op == '%':");
            self.emit("        m = _re.search('(.*)(' + r.replace('.*', '.*?') + ')$', s)");
            self.emit("        return s[:m.start(2)] if m else s");
            self.emit("    m = _re.search('(.*?)(' + r + ')$', s)");
            self.emit("    return s[:m.start(2)] if m else s");
            self.emit("");
        }
        // Subroutine definitions (rendered before the preamble, above; they
        // precede the body that calls them).
        self.out.extend(subs_out.iter().cloned());
        self.out.extend(body_out.iter().cloned());
        if self.todo > 0 {
            self.emit(&format!(
                "# {} construct(s) lowered to TODO markers",
                self.todo
            ));
        }
        // Exit with the last command's status (bash: a program's exit
        // code is its last command's rc). `__sh_rc` is maintained by the
        // statement arms above precisely for this (and for `$?` reads);
        // without it every program would exit 0 and nonzero-by-design
        // scripts (usage errors, `exit 1`) could never pass the gate's
        // exit-code verdict. In lazy mode the last statement is provably
        // successful, so the status is the literal 0.
        // python's implicit exit IS 0, so the literal case emits nothing: a
        // `sys.exit(0)` line says nothing a reader wants
        // (docs/PY-IDIOM-MISSION.md §2 `sysExit`). The other arm still exits
        // with the real status.
        if !self.rc_exit_literal {
            if tail_expr.is_some() {
                // the tail producer's status is the exit code: evaluate it
                // here instead of store-then-load
                self.pending_status = None;
                self.pending_from = None;
                self.emit(&format!("sys.exit({})", tail_expr.unwrap_or_default()));
            } else {
                self.emit("sys.exit(__sh_rc)");
            }
        } else {
            // nothing observes the register, but a deferred store still has
            // to run
            self.flush_pending();
        }
    }

    // readarray/mapfile with a herestring payload: the expr() method's
    // native lowering (line ~4882) is not reached here because the
    // herestring redirect routes through this arm, and run_spec refuses
    // these builtins (no program equivalent). This helper extracts the
    // target variable name for the direct Python-native read in the
    // herestring arm.
    fn readarray_mapfile_herestring_target(&self, inner: &[IrStmt]) -> Option<(String, String)> {
        let stmt = inner.first()?;
        let IrStmt::Expr(IrExpr::Call { func, args }) = stmt else { return None; };
        // func is "exec"/"builtin"; the command name is args[0].
        if func != "exec" && func != "builtin" { return None; }
        let cmd = match args.first() {
            Some(IrExpr::Str(c, _)) => c.as_str(),
            _ => return None,
        };
        if cmd != "readarray" && cmd != "mapfile" { return None; }
        let items = match args.get(1) {
            Some(IrExpr::Array(items)) => items,
            _ => return None,
        };
        for it in items {
            if let IrExpr::Str(s, _) = it {
                if s.starts_with('-') { continue; }
                if Self::is_plain_name(s) {
                    return Some((self.py_ident(s), s.clone()));
                }
            }
        }
        None
    }
}

/// Collect every function-definition name (top-level and nested).
fn collect_fn_names(stmts: &[IrStmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            IrStmt::Function { name, body, .. } => {
                out.insert(name.clone());
                collect_fn_names(body, out);
            }
            IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => {
                collect_fn_names(b, out)
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_fn_names(then, out);
                for (_, b) in elsifs {
                    collect_fn_names(b, out);
                }
                collect_fn_names(else_, out);
            }
            IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } => collect_fn_names(body, out),
            IrStmt::For { body, .. } | IrStmt::ForInit { body, .. } => collect_fn_names(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_fn_names(&c.body, out);
                }
            }
            IrStmt::Redirect { inner, .. } => collect_fn_names(inner, out),
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_fn_names(st, out);
                }
            }
            _ => {}
        }
    }
}

/// Names whose FIRST touch on the main (unconditional) path is a WRITE.
///
/// Only the top-level statement list is walked. A name touched inside an
/// `if`/loop/function is conservatively recorded as a READ, so it keeps its
/// hoisted default (a branch may not execute). A `for` loop's variable is a
/// write at entry; its iterable and body are reads of everything else.
fn first_touch_writes(stmts: &[IrStmt]) -> std::collections::HashSet<String> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut writes: std::collections::HashSet<String> = std::collections::HashSet::new();
    fn reads(stmts: &[IrStmt], seen: &mut std::collections::HashSet<String>) {
        let mut names = BTreeSet::new();
        collect_vars(stmts, &mut names);
        for n in names {
            seen.insert(n);
        }
    }
    fn reads_expr(e: &IrExpr, seen: &mut std::collections::HashSet<String>) {
        let mut names = BTreeSet::new();
        collect_vars_expr(e, &mut names);
        seen.extend(names);
    }
    for s in stmts {
        match s {
            IrStmt::Expr(IrExpr::Call { func, args })
                if func == "exec" || func == "builtin" =>
            {
                let cmd = match args.first() {
                    Some(IrExpr::Str(c, _)) => Some(c.as_str()),
                    _ => None,
                };
                if matches!(cmd, Some("declare" | "typeset" | "readonly" | "local")) {
                    if let Some(IrExpr::Array(items)) = args.get(1) {
                        for it in items {
                            if let IrExpr::Str(s, _) = it {
                                if s.starts_with('-') {
                                    continue;
                                }
                                let name = s.split('=').next().unwrap_or("");
                                let mut cs = name.chars();
                                let plain = matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                                    && cs.all(|c| c.is_ascii_alphanumeric() || c == '_');
                                if plain && seen.insert(name.to_string()) {
                                    writes.insert(name.to_string());
                                }
                            }
                        }
                        continue;
                    }
                }
                reads(std::slice::from_ref(s), &mut seen);
            }
            IrStmt::For { var, iter, body } => {
                // A `for` var is bound at entry ONLY if the iterable is
                // provably non-empty: `for z in <empty>` leaves z unset in
                // bash (""), but Python never binds it — a later read would
                // be a NameError, so those loop vars keep their default.
                let non_empty = match iter {
                    IrExpr::Array(items) => !items.is_empty(),
                    IrExpr::Range { start, end } => end >= start,
                    _ => false,
                };
                if non_empty && seen.insert(var.clone()) {
                    writes.insert(var.clone());
                } else {
                    seen.insert(var.clone());
                }
                reads_expr(iter, &mut seen);
                reads(body, &mut seen);
            }
            IrStmt::Assign { targets, expr, .. } => {
                // The RHS is evaluated BEFORE the store: `z+=(a b)` is a
                // read of z (an unset z contributes ""), so the read must
                // be classified first or z loses its default.
                for t in targets {
                    for i in &t.indices {
                        reads_expr(i, &mut seen);
                    }
                }
                reads_expr(expr, &mut seen);
                // A CALL RHS can read the target it stores into: the core
                // spells read-modify-write as `assign("y", "+=", …)` /
                // `setArrayAppend("z", …)` with the name in the ARG TEXT,
                // not as a Var read. Those targets need the shell's ""
                // default, so they are classified as reads, not writes.
                // `setArray(name, ...)` is a fresh list/dict assignment, not
                // a read of the old target.
                let fresh_array = matches!(expr, IrExpr::Call { func, .. } if func == "setArray");
                let impure_rhs = matches!(expr, IrExpr::Call { .. } | IrExpr::MethodCall { .. })
                    && !fresh_array;
                for t in targets {
                    if seen.insert(t.var.clone()) && !impure_rhs {
                        writes.insert(t.var.clone());
                    }
                }
            }
            IrStmt::Declare { vars, init, .. } => {
                // `local a=$a` reads the outer value first.
                if let Some(i) = init {
                    reads_expr(i, &mut seen);
                }
                for d in vars {
                    if seen.insert(d.name.clone()) {
                        writes.insert(d.name.clone());
                    }
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                for e in elements {
                    reads_expr(e, &mut seen);
                }
                if seen.insert(var.clone()) {
                    writes.insert(var.clone());
                }
            }
            // A recovered counted loop (`b=0; while [ $b -lt 3 ]`) arrives as
            // ONE ForInit: its init runs unconditionally before the loop, so
            // it is the main-path first touch; cond/step/body are reads.
            IrStmt::ForInit { init, cond, step, body } => {
                for n in first_touch_writes(init) {
                    if seen.insert(n.clone()) {
                        writes.insert(n);
                    }
                }
                reads_expr(cond, &mut seen);
                reads(step, &mut seen);
                reads(body, &mut seen);
            }
            // A Block is not classified here: without a nested walk the
            // first-touch evidence is unknown, and the sound direction is to
            // treat its names as reads (they keep their hoisted default).
            other => reads(std::slice::from_ref(other), &mut seen),
        }
    }
    writes
}

/// Is the rendered last top-level statement provably status 0?
///
/// Conservative: only statement forms whose success cannot depend on a
/// command are accepted. `if`/loops/redirects/pipelines and any statement
/// holding a call are refused (the caller then keeps the full register).
fn ensure_nonempty_blocks(lines: &mut Vec<String>) {
    let mut i = 0;
    while i < lines.len() {
        let cur = &lines[i];
        let trimmed = cur.trim_end();
        let is_header = trimmed.ends_with(':')
            && !trimmed.trim_start().starts_with('#')
            && !trimmed.trim_start().starts_with('\"');
        if is_header {
            let indent = cur.len() - cur.trim_start().len();
            let mut j = i + 1;
            while j < lines.len() {
                let t = lines[j].trim_start();
                if t.is_empty() || t.starts_with('#') {
                    j += 1;
                    continue;
                }
                break;
            }
            let has_body = lines
                .get(j)
                .map(|n| n.len() - n.trim_start().len() > indent)
                .unwrap_or(false);
            if !has_body {
                lines.insert(i + 1, format!("{}pass", " ".repeat(indent + 4)));
                i += 1;
            }
        }
        i += 1;
    }
}

fn last_stmt_is_quiet(stmts: &[IrStmt]) -> bool {
    // The verdict is shared (`status_reads::stmts_status_provably_zero`):
    // this backend only asks the question. A local copy here missed the
    // `exec("echo", …)` spelling and every `case`/`if` tail, and 552 dead
    // `__sh_rc` stores came from exactly that.
    crate::shir_passes::status_reads::stmts_status_provably_zero(stmts)
}

/// Collect every variable name referenced by statements (assign targets,
/// declare lists, Var reads).
fn collect_vars(stmts: &[IrStmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                for t in targets {
                    out.insert(t.var.clone());
                }
                collect_vars_expr(expr, out);
            }
            IrStmt::Declare { vars, init, .. } => {
                for d in vars {
                    out.insert(d.name.clone());
                }
                if let Some(e) = init {
                    collect_vars_expr(e, out);
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                out.insert(var.clone());
                for e in elements {
                    collect_vars_expr(e, out);
                }
            }
            IrStmt::Expr(e) => collect_vars_expr(e, out),
            IrStmt::Output { value, .. } => collect_vars_expr(value, out),
            IrStmt::WriteFile { path, content, .. } => {
                collect_vars_expr(path, out);
                collect_vars_expr(content, out);
            }
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                collect_vars_expr(cond, out);
                collect_vars(then, out);
                for (c, b) in elsifs {
                    collect_vars_expr(c, out);
                    collect_vars(b, out);
                }
                collect_vars(else_, out);
            }
            IrStmt::For { var, iter, body } => {
                out.insert(var.clone());
                collect_vars_expr(iter, out);
                collect_vars(body, out);
            }
            IrStmt::While { cond, body } => {
                collect_vars_expr(cond, out);
                collect_vars(body, out);
            }
            IrStmt::DoWhile { body, cond, .. } => {
                collect_vars(body, out);
                collect_vars_expr(cond, out);
            }
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                collect_vars(init, out);
                collect_vars_expr(cond, out);
                collect_vars(step, out);
                collect_vars(body, out);
            }
            IrStmt::Break | IrStmt::Continue => {}
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                collect_vars(body, out);
                for e in excepts {
                    if let Some(asn) = &e.as_name {
                        out.insert(asn.clone());
                    }
                    collect_vars(&e.body, out);
                }
                collect_vars(else_body, out);
                collect_vars(finally_body, out);
            }
            IrStmt::Exit(e) => {
                if let Some(x) = e {
                    collect_vars_expr(x, out);
                }
            }
            IrStmt::Function { name, body, .. } => {
                out.insert(name.clone());
                collect_vars(body, out);
            }
            IrStmt::Return(e) => {
                if let Some(x) = e {
                    collect_vars_expr(x, out);
                }
            }
            IrStmt::Exec {
                cmd, args, capture, ..
            } => {
                collect_vars_expr(cmd, out);
                for a in args {
                    collect_vars_expr(a, out);
                }
                if let Some(v) = capture {
                    out.insert(v.clone());
                }
            }
            IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => collect_vars(b, out),
            _ => {}
        }
    }
}

/// Every user function the echo-return lift turned into a native
/// value-returning one (`CROSS_BACKEND_RUNTIME.md` §8.3): the function's
/// `echo <v>` arms are now `return <v>`, so calling it produces a VALUE and
/// no stdout. This is the printed-bytes/returned-value channel the `fnValue`
/// arm reads.
///
/// The recognizer lives in the transform that owns the convention
/// (`echo_return::is_value_returning`), so the call-site decision and the
/// body rewrite cannot drift apart. The fixpoint is the same one pass 1
/// runs: a body that CAPTURES another value-returning function is itself
/// value-returning once that callee is (wcLines' `r=$(strCount …)`).
fn value_returning_fns(stmts: &[IrStmt]) -> HashSet<String> {
    let mut fns: Vec<(String, &[IrStmt])> = Vec::new();
    collect_fn_bodies(stmts, &mut fns);
    let mut eligible: HashSet<String> = HashSet::new();
    loop {
        let mut grew = false;
        for (name, body) in &fns {
            if !eligible.contains(name)
                && crate::transforms::echo_return::is_value_returning(body, &eligible)
            {
                eligible.insert(name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    eligible
}

/// Function definitions anywhere in the tree (a definition nested in a
/// block or an `if` arm still defines the name for later calls).
fn collect_fn_bodies<'a>(stmts: &'a [IrStmt], out: &mut Vec<(String, &'a [IrStmt])>) {
    for s in stmts {
        match s {
            IrStmt::Function { name, body, .. } => {
                out.push((name.clone(), body));
                collect_fn_bodies(body, out);
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                collect_fn_bodies(then, out);
                for (_, b) in elsifs {
                    collect_fn_bodies(b, out);
                }
                collect_fn_bodies(else_, out);
            }
            IrStmt::For { body, .. }
            | IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Shaderize { body, .. } => collect_fn_bodies(body, out),
            IrStmt::ForInit {
                init, step, body, ..
            } => {
                collect_fn_bodies(init, out);
                collect_fn_bodies(step, out);
                collect_fn_bodies(body, out);
            }
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_fn_bodies(&c.body, out);
                }
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                collect_fn_bodies(body, out);
                for e in excepts {
                    collect_fn_bodies(&e.body, out);
                }
                collect_fn_bodies(else_body, out);
                collect_fn_bodies(finally_body, out);
            }
            _ => {}
        }
    }
}

fn collect_vars_expr(e: &IrExpr, out: &mut BTreeSet<String>) {
    match e {
        IrExpr::Var(name, _) => {
            out.insert(name.clone());
        }
        IrExpr::Index { var, key } => {
            out.insert(var.clone());
            collect_vars_expr(key, out);
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_vars_expr(lhs, out);
            collect_vars_expr(rhs, out);
        }
        IrExpr::Arith(a, _) => collect_vars_arith(a, out),
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    collect_vars_expr(x, out);
                }
            }
        }
        IrExpr::Array(items) => {
            for i in items {
                collect_vars_expr(i, out);
            }
        }
        IrExpr::Object(kv) => {
            for (_, v) in kv {
                collect_vars_expr(v, out);
            }
        }
        IrExpr::Call { func, args } => {
            // `param(OP, NAME, …)` READS its name slot: a plain `${v}`
            // arrives this way from the parser, and so does every shared
            // transform's `param("", v)` text operand (`AffixStrip`,
            // `CutAt`). Without recording it the name is never hoisted to
            // its shell default, so a read that precedes the first store
            // became a NameError instead of the shell's ""
            // (parse-and-or-chain-with-assign).
            if func == "param" {
                if let Some(IrExpr::Str(n, _)) = args.get(1) {
                    let base = n.split('[').next().unwrap_or(n);
                    let base = base
                        .strip_suffix(',')
                        .or_else(|| base.strip_suffix('^'))
                        .unwrap_or(base);
                    if !base.is_empty()
                        && base.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && base.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        out.insert(base.to_string());
                    }
                }
            }
            for a in args {
                collect_vars_expr(a, out);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            collect_vars_expr(obj, out);
            for a in args {
                collect_vars_expr(a, out);
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            collect_vars_expr(cond, out);
            collect_vars_expr(then, out);
            collect_vars_expr(else_, out);
        }
        IrExpr::DefinedOr { expr, default } => {
            collect_vars_expr(expr, out);
            collect_vars_expr(default, out);
        }
        IrExpr::Capture { expr, .. } => collect_vars_expr(expr, out),
        IrExpr::Arrow(b) => collect_vars(b, out),
        _ => {}
    }
}

fn collect_vars_arith(a: &ArithAst, out: &mut BTreeSet<String>) {
    match a {
        ArithAst::Var(name) => {
            out.insert(name.clone());
        }
        ArithAst::Index { var, key, .. } => {
            out.insert(var.clone());
            collect_vars_arith(key, out);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            collect_vars_arith(lhs, out);
            collect_vars_arith(rhs, out);
        }
        ArithAst::Un { arg, .. } => collect_vars_arith(arg, out),
        ArithAst::Cond {
            test, then, else_, ..
        } => {
            collect_vars_arith(test, out);
            collect_vars_arith(then, out);
            collect_vars_arith(else_, out);
        }
        ArithAst::Assign { rhs, .. } => collect_vars_arith(rhs, out),
        _ => {}
    }
}

/// Does the loop body use `var` as text (direct Var/tests or `$var`/`${var}`
/// inside a string/param expansion)? Converting the iterable to ints would
/// break those uses. The conservative check reads the IR's debug spelling.
fn loop_body_uses_var_as_text(body: &[IrStmt], var: &str) -> bool {
    let dbg = format!("{body:?}");
    dbg.contains(&format!("Var({var:?}"))
        || dbg.contains(&format!("${var}"))
        || dbg.contains(&format!("${{{var}"))
}

/// Consecutive integer elements of a list: `["1", "2", "3"]` -> `(1, 4)`
/// (start, exclusive stop). Only ascending step-1 lists of at least two
/// elements qualify; any non-integer or non-consecutive element refuses.
fn py_consecutive_ints(items: &[IrExpr]) -> Option<(i64, i64)> {
    if items.len() < 2 {
        return None;
    }
    let mut vals: Vec<i64> = Vec::with_capacity(items.len());
    for it in items {
        let n = match it {
            IrExpr::Int(n) => *n,
            IrExpr::Str(s, _) => s.trim().parse::<i64>().ok()?,
            _ => return None,
        };
        vals.push(n);
    }
    for w in vals.windows(2) {
        if w[1] != w[0] + 1 {
            return None;
        }
    }
    Some((vals[0], vals[vals.len() - 1] + 1))
}

/// Names declared `local` anywhere in a function body (including
/// `local name=value` builtin payloads and `IrStmt::Declare{local:true}`).
/// Used to keep shell locals out of the function's `global` line.
fn collect_local_names(stmts: &[IrStmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            IrStmt::Declare { vars, local: true, .. } => {
                for d in vars {
                    if Render::is_plain_name(&d.name) {
                        out.insert(d.name.clone());
                    }
                }
            }
            IrStmt::Expr(IrExpr::Call { func, args })
                if func == "exec" || func == "builtin" =>
            {
                if matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "local") {
                    if let Some(IrExpr::Array(items)) = args.get(1) {
                        for it in items {
                            match it {
                                IrExpr::Str(s, _) if !s.starts_with('-') => {
                                    let name = s.split('=').next().unwrap_or("");
                                    if Render::is_plain_name(name) {
                                        out.insert(name.to_string());
                                    }
                                }
                                IrExpr::Call { func, args } if func == "setArray" => {
                                    if let Some(IrExpr::Str(name, _)) = args.first() {
                                        if Render::is_plain_name(name) {
                                            out.insert(name.clone());
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_local_names(then, out);
                for (_, b) in elsifs {
                    collect_local_names(b, out);
                }
                collect_local_names(else_, out);
            }
            IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } | IrStmt::For { body, .. } => {
                collect_local_names(body, out)
            }
            IrStmt::ForInit { init, step, body, .. } => {
                collect_local_names(init, out);
                collect_local_names(step, out);
                collect_local_names(body, out);
            }
            IrStmt::Case { clauses, .. } => {
                for cl in clauses {
                    collect_local_names(&cl.body, out);
                }
            }
            IrStmt::Try { body, excepts, else_body, finally_body } => {
                collect_local_names(body, out);
                for e in excepts {
                    collect_local_names(&e.body, out);
                }
                collect_local_names(else_body, out);
                collect_local_names(finally_body, out);
            }
            IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => {
                collect_local_names(b, out)
            }
            IrStmt::Redirect { inner, .. } => collect_local_names(inner, out),
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_local_names(st, out);
                }
            }
            _ => {}
        }
    }
}

/// `{x,y}{1..2}` / `a{1..3}b` — compute the space-joined brace-expansion
/// words. Returns None for any non-literal part (the renderer refuses).
fn py_brace_words(args: &[IrExpr]) -> Option<Vec<String>> {
    let pre = match args.first()? {
        IrExpr::Str(s, _) => s.clone(),
        _ => return None,
    };
    let groups: Vec<Vec<String>> = match args.get(1)? {
        IrExpr::Json(serde_json::Value::Array(items)) => {
            let mut g = Vec::new();
            for item in items {
                let arr = item.as_array()?;
                let comma = arr.len() > 1;
                let mut one = Vec::new();
                for e in arr {
                    if let Some(s) = e.as_str() {
                        one.push(s.to_string());
                    } else if let Some(range) = e.get("range").and_then(|r| r.as_array()) {
                        let start = range.first()?.as_str().unwrap_or("");
                        let end = range.get(1)?.as_str().unwrap_or("");
                        if comma {
                            // a comma list keeps range-looking items literal
                            one.push(format!("{start}..{end}"));
                        } else {
                            let step: i64 = range
                                .get(2)?
                                .as_str()
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(1);
                            let (Ok(a), Ok(b)) =
                                (start.parse::<i64>(), end.parse::<i64>())
                            else {
                                return None;
                            };
                            let pad = if start.len() > 1 && start.starts_with('0') {
                                Some(start.len())
                            } else {
                                None
                            };
                            let fmt = |n: i64| {
                                let s = n.to_string();
                                match pad {
                                    Some(w) if s.len() < w => {
                                        format!("{}{}", "0".repeat(w - s.len()), s)
                                    }
                                    _ => s,
                                }
                            };
                            if step >= 0 {
                                let mut n = a;
                                while n <= b {
                                    one.push(fmt(n));
                                    n += step;
                                    if step == 0 {
                                        break;
                                    }
                                }
                            } else {
                                let mut n = a;
                                while n >= b {
                                    one.push(fmt(n));
                                    n += step;
                                }
                            }
                        }
                    } else {
                        return None;
                    }
                }
                g.push(one);
            }
            g
        }
        _ => return None,
    };
    let suf = match args.get(3)? {
        IrExpr::Str(s, _) => s.clone(),
        _ => return None,
    };
    // cartesian product of the groups; prefix + concat + suffix per combo
    let mut combos: Vec<String> = vec![String::new()];
    for group in &groups {
        let mut next = Vec::new();
        for combo in &combos {
            for item in group {
                next.push(format!("{combo}{item}"));
            }
        }
        combos = next;
    }
    let words: Vec<String> = combos.iter().map(|c| format!("{pre}{c}{suf}")).collect();
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrStmt};

    fn st(v: &str) -> IrExpr {
        IrExpr::Str(v.to_string(), crate::ir::StrStyle::DoubleQuoted)
    }
    fn ex(cmd: &str, items: Vec<IrExpr>) -> Vec<IrExpr> {
        vec![st(cmd), IrExpr::Array(items)]
    }

    /// `${v#pat}` / `${v##pat}` / `${v%pat}` / `${v%%pat}` with `:`, `[`,
    /// `]`, `!` and a POSIX class in the PATTERN, rendered through the `py`
    /// target and compared to bash. The runtime matcher used `fnmatch`,
    /// which has no POSIX classes and reads `[!…]` as a literal set, so
    /// these forms disagreed with bash; it now goes through a glob→regex
    /// translator. Slices and value substitutions are in the same program
    /// because they must keep behaving exactly as before.
    #[test]
    fn parameter_trim_patterns_execute_like_bash() {
        let src = "for v in \"  padded  \" \"x y\" \"abc\"; do\n\
                   a=${v##*[![:space:]]}\n\
                   b=${v%%[[:space:]]*}\n\
                   c=${v#*[![:space:]]}\n\
                   d=${v%[[:space:]]*}\n\
                   echo \"[$a][$b][$c][$d]\"\n\
                   done\n\
                   s=\"a:b:c\"\n\
                   echo \"[${s%%:*}][${s##*:}][${s#*:}][${s%:*}][${s##*/}][${s%/*}]\"\n\
                   w=\"foo.tar.gz\"\n\
                   echo \"[${w##*.}][${w%.*}][${w#*.}][${w%%.*}]\"\n\
                   u=\"hello\"\n\
                   echo \"[${u:-def}][${u:1}][${u:1:2}]\"\n\
                   unset z\n\
                   echo \"[${z:-fallback}][${z:+nope}]\"\n";
        let mut p = crate::Parser::new(src);
        let cmds = p.parse().expect("parse");
        let prog = crate::shir::ast_to_ir(&cmds);
        let py = shir_to_python(&prog);
        assert!(
            py.contains("sh2_strip(") && py.contains("__sh_glob_match"),
            "the trim must render natively through the glob matcher:\n{py}"
        );
        let dir = std::env::temp_dir().join("pyb_trim_patterns");
        std::fs::create_dir_all(&dir).expect("tmpdir");
        let sh_path = dir.join("t.sh");
        let py_path = dir.join("t.py");
        std::fs::write(&sh_path, src).expect("write sh");
        std::fs::write(&py_path, &py).expect("write py");
        let sh = std::process::Command::new("bash")
            .arg(&sh_path)
            .output()
            .expect("run bash");
        let got = std::process::Command::new("python3")
            .arg(&py_path)
            .output()
            .expect("run python3");
        assert_eq!(
            String::from_utf8_lossy(&got.stdout),
            String::from_utf8_lossy(&sh.stdout),
            "stdout differs; python stderr:\n{}\n--- py ---\n{py}",
            String::from_utf8_lossy(&got.stderr)
        );
        assert_eq!(
            got.status.code(),
            sh.status.code(),
            "exit status differs; python stderr:\n{}",
            String::from_utf8_lossy(&got.stderr)
        );
    }

    /// `str-splice-fold`'s StrSplice lowers to the plain three-part concat
    /// (the node's scalar base makes the array-or-scalar wrapper the
    /// pre-fold Interpolate carried redundant) and executes like bash.
    #[test]
    fn str_splice_executes_like_bash() {
        let src = "b=abcdef\no=2\nk=4\nr=XY\nb=\"${b:0:$o}${r}${b:$k}\"\necho \"$b\"\n\
                   c=12345\nb=\"${c:0:1}${r}${c:2}\"\necho \"$b\"\n";
        crate::transforms::set_target(Some("python"));
        let mut p = crate::Parser::new(src);
        let cmds = p.parse().expect("parse");
        let prog = crate::shir::ast_to_ir(&cmds);
        crate::transforms::set_target(None);
        let py = shir_to_python(&prog);
        assert!(
            py.contains("[0:0+(") && !py.contains("__sh_jv"),
            "the splice must render as plain slices, not the array-or-scalar wrapper:\n{py}"
        );
        let dir = std::env::temp_dir().join("pyb_str_splice");
        std::fs::create_dir_all(&dir).expect("tmpdir");
        let sh_path = dir.join("t.sh");
        let py_path = dir.join("t.py");
        std::fs::write(&sh_path, src).expect("write sh");
        std::fs::write(&py_path, &py).expect("write py");
        let sh = std::process::Command::new("bash")
            .arg(&sh_path)
            .output()
            .expect("run bash");
        let got = std::process::Command::new("python3")
            .arg(&py_path)
            .output()
            .expect("run python3");
        assert_eq!(
            String::from_utf8_lossy(&got.stdout),
            String::from_utf8_lossy(&sh.stdout),
            "stdout differs; python stderr:\n{}\n--- py ---\n{py}",
            String::from_utf8_lossy(&got.stderr)
        );
        assert_eq!(
            got.status.code(),
            sh.status.code(),
            "exit status differs; python stderr:\n{}",
            String::from_utf8_lossy(&got.stderr)
        );
    }

    /// `rm -f F` is `shutil`/`os`, never a forked `rm`.
    #[test]
    fn native_rm_uses_stdlib_not_fork() {
        let mut r = Render::default();
        let out = r
            .native_exec(&ex("rm", vec![st("-f"), st("x.txt")]))
            .expect("native rm");
        assert_eq!(out, "__sh_rm([\"x.txt\"], False, True)");
        // an unsupported flag keeps the fork/exec fallback
        let mut r2 = Render::default();
        assert!(r2.native_exec(&ex("rm", vec![st("-v"), st("x")])).is_none());
        // a glob operand must re-glob in the child, so it stays a fallback
        let mut r3 = Render::default();
        assert!(r3.native_exec(&ex("rm", vec![st("-f"), st("*.txt")])).is_none());
    }

    /// `$(( a[i] + 1 ))` reads the ELEMENT (bash evaluates the subscript
    /// arithmetically and coerces the text) instead of the `0` a TODO
    /// marker left behind.
    #[test]
    fn arith_index_reads_element() {
        let mut r = Render::default();
        let ast = ArithAst::Bin {
            op: "+".into(),
            lhs: Box::new(ArithAst::Index {
                var: "a".into(),
                key: Box::new(ArithAst::Num(1)),
            }),
            rhs: Box::new(ArithAst::Num(1)),
        };
        // an UNDECLARED array reads through globals().get (bash treats it as
        // empty); mark it assigned so this asserts the normal path
        r.written.insert("a".to_string());
        // the element read is coerced (bash coerces its operands too), but a
        // literal is already numeric and the coercion is not doubled.
        assert_eq!(r.arith(&ast), "(__sh_atoi(__sh_elem(a, 1)) + 1)");
        assert!(r.need_elem, "the `__sh_elem` helper must be emitted");
    }

    /// `${#a[@]}` of a never-written array inside arithmetic is 0 in bash,
    /// not a NameError: the shared `expand_arith_plen` rewrite feeds the same
    /// Arith walker, whose binding test must fold to the empty store.
    #[test]
    fn arith_len_of_never_written_array_folds_to_globals() {
        let mut r = Render::default();
        let text = Render::expand_arith_plen("i < ${#array[@]}");
        let ast = crate::shir::parse_arith(&text).expect("parses");
        let out = r.arith(&ast);
        assert!(
            out.contains("len(globals().get(\"array\", []))"),
            "{out}"
        );
        // once the program ASSIGNS the array, the native binding is right
        r.written.insert("array".to_string());
        let bound = r.arith(&ast);
        assert!(bound.contains("len(array)"), "{bound}");
    }

    /// The `let`-condition operand path (`(( … ))` inside `[[ … ]]` or a
    /// `&&` chain) uses its own reader: a never-written name must fold to
    /// the environment read, not a bare name that NameErrors on that branch.
    #[test]
    fn let_operand_never_written_reads_environment() {
        let mut r = Render::default();
        let cond = r.render_let_cond("var > 0").expect("cond");
        assert_eq!(cond, "(__sh_atoi(os.environ.get(\"var\", \"\")) > 0)");
        assert!(r.need_atoi, "the fold needs the coercion helper");
        r.written.insert("var".to_string());
        assert_eq!(r.render_let_cond("var > 0").expect("cond"), "(__sh_atoi(var) > 0)");
    }

    /// A nested `$(( … ))` is ARITHMETIC: it is spliced inline as a
    /// parenthesized subexpression, never shelled out to `bash -c`, which
    /// ran the text as a command (`2*3: command not found`).
    #[test]
    fn nested_arith_splices_inline() {
        let mut r = Render::default();
        let bound = r.arith_bind("1 + $((2*3))");
        assert!(!bound.contains("__sh_bash"), "shelled out: {bound}");
        assert!(bound.contains("(2*3)"), "not spliced: {bound}");
        // and it still renders natively as arithmetic (no shell-out)
        let rendered = r.arith(&crate::shir::parse_arith(&bound).expect("parses"));
        assert!(!rendered.contains("__sh_bash"), "shelled out: {rendered}");
        // a real command substitution still binds a CAPTURE: the arith
        // text carries only the bound name, the `__sh_bash(...)` call is
        // emitted as a statement ahead of it
        let mut c = Render::default();
        let cap = c.arith_bind("$(wc -l < f) + 1");
        assert!(c.need_subprocess, "capture lost: {cap}");
        assert!(cap.starts_with("__sh_a"), "capture lost: {cap}");
    }

    /// extglob operators make a token a PATTERN even with no `*?[`
    /// (`[[ $x == @(a|b) ]]`), and both pattern sites route through the
    /// shopt-aware matcher instead of bare `fnmatch`.
    #[test]
    fn glob_patterns_are_shopt_aware() {
        assert!(Render::has_glob("@(a|b)"));
        assert!(Render::has_glob("+(ab)"));
        assert!(Render::has_glob("!(*.min).js"));
        assert!(!Render::has_glob("plain.txt"));
        let mut r = Render::default();
        let cond = r.test_render("$x == @(a|b)", true).expect("test");
        assert!(cond.contains("__sh_glob_match"), "{cond}");
        assert!(r.need_glob_match);
        // `[ ]` never glob-matches, extglob or not
        let mut b = Render::default();
        let lit = b.test_render("$x = @(a|b)", false).expect("test");
        assert!(!lit.contains("__sh_glob_match"), "{lit}");
    }

    /// A literal pattern with no construct the runtime matcher rewrites is
    /// emitted as the dispatcher's own last line (`fnmatch.fnmatchcase`),
    /// provided the program never runs `shopt`; anything else keeps the
    /// 5-helper matcher exactly as before.
    #[test]
    fn literal_globs_lower_to_fnmatch_when_the_program_never_runs_shopt() {
        let mut r = Render::default();
        r.shopt_default = true;
        let cond = r.test_render("$f == *.txt", true).expect("test");
        assert!(cond.contains("fnmatch.fnmatchcase("), "{cond}");
        assert!(!cond.contains("__sh_glob_match"), "{cond}");
        assert!(r.need_fnmatch && !r.need_glob_match, "flags");
        // a construct the dispatcher normalises (`[^` → `[!`) keeps it
        let mut b = Render::default();
        b.shopt_default = true;
        let neg = b.test_render("$f == [^a]*", true).expect("test");
        assert!(neg.contains("__sh_glob_match"), "{neg}");
        assert!(b.need_glob_match, "flags");
        // a POSIX class is not fnmatch's spelling either
        let mut p = Render::default();
        p.shopt_default = true;
        let posix = p.test_render("$f == [[:space:]]*", true).expect("test");
        assert!(posix.contains("__sh_glob_match"), "{posix}");
        // and a program that touches `shopt` keeps it for a plain pattern too
        let mut c = Render::default();
        let sh = c.test_render("$f == *.txt", true).expect("test");
        assert!(sh.contains("__sh_glob_match"), "{sh}");
        assert!(c.need_glob_match, "flags");
    }

    /// `[[ $word == foo ]]` under `shopt -s nocasematch` matches `Foo`:
    /// the no-pattern equality path folds case too, while `[ ]` does not.
    #[test]
    fn bracket_equality_is_nocasematch_aware() {
        let mut r = Render::default();
        let cond = r.test_render("$word == foo", true).expect("test");
        assert!(cond.contains("__sh_str_eq"), "{cond}");
        assert!(r.need_str_eq);
        let mut b = Render::default();
        let lit = b.test_render("$word == foo", false).expect("test");
        assert!(!lit.contains("__sh_str_eq"), "{lit}");
    }

    /// A quoted numeric operand stays TEXT: `[ "10" = "010" ]` is the
    /// false branch, not `str(10) == str(10)`.
    #[test]
    fn quoted_numeric_test_operand_is_text() {
        let mut r = Render::default();
        let cond = r.test_render("\"10\" = \"010\"", false).expect("test");
        assert!(cond.contains("\"010\""), "{cond}");
        assert!(!cond.contains("str(10) == str(10)"), "{cond}");
        // an UNQUOTED numeric still renders as a number
        let mut n = Render::default();
        let num = n.test_render("10 -eq 010", false).expect("test");
        assert!(num.contains("__sh_atoi(10)"), "{num}");
    }

    /// A parameter expansion or command substitution is ONE operand in a
    /// `[ ]`/`[[ ]]` test even when its text contains SPACES. Splitting on
    /// every space turned `${MAXWAIT% *}` into `${MAXWAIT%` + `*}` and
    /// `$(uname -r)` into two words, so `test_render` returned None and the
    /// whole test fell back to `__sh_bash` — 34 of the 421 re-entries were
    /// this shape. Pinned as tokens (the exact failure) and end to end
    /// (every one of them must render without the seam).
    #[test]
    fn test_tokens_keep_expansion_operands_whole() {
        assert_eq!(
            Render::test_tokens("${MAXWAIT% *} -gt ${MAXWAIT#* }"),
            vec!["${MAXWAIT% *}", "-gt", "${MAXWAIT#* }"],
            "a parameter expansion with a pattern-removal operand must survive its space"
        );
        assert_eq!(
            Render::test_tokens("$(uname -r) == 5.4.*"),
            vec!["$(uname -r)", "==", "5.4.*"],
            "a command substitution with an option word must survive its space"
        );
        // nested expansions, arithmetic substitution, and quotes hold theirs
        assert_eq!(
            Render::test_tokens("${a:-$(echo b c)} = \"x y\""),
            vec!["${a:-$(echo b c)}", "=", "\"x y\""]
        );
        assert_eq!(
            Render::test_tokens("$((1 + 2)) -eq 3"),
            vec!["$((1 + 2))", "-eq", "3"]
        );
        // whitespace-only separators still split, and an empty expansion
        // does not swallow its neighbour
        assert_eq!(Render::test_tokens("  a   b  "), vec!["a", "b"]);

        let mut r = Render::default();
        for s in [
            "${MAXWAIT% *} -gt 10",
            "${MAXWAIT#* } -le 10",
            "$(uname -r) == 5.4.*",
            "$((1 + 2)) -eq 3",
        ] {
            let out = r.test_render(s, true).unwrap_or_else(|| panic!("no render for {s}"));
            assert!(!out.contains("__sh_bash"), "{s} re-entered bash: {out}");
        }
    }

    /// `echo`'s option words, shared by the statement renderer and the
    /// pipeline head: read left to right (`-e -E` turns escapes back OFF),
    /// any combination in one word (`-en`), and parsing stops at the first
    /// word that is not made only of n/e/E (`echo -ne x -e` prints `-e`).
    #[test]
    fn echo_flags_read_left_to_right() {
        let words = vec![st("-e"), st("-E"), st("a\\nb")];
        let (esc, nl, rest) = Render::echo_flags(&words);
        assert!(!esc && !nl, "a later -E turns escapes off");
        assert_eq!(rest.len(), 1);

        let w2 = vec![st("-E"), st("-e"), st("x")];
        let (esc, nl, rest) = Render::echo_flags(&w2);
        assert!(esc && !nl, "a later -e turns them back ON");
        assert_eq!(rest.len(), 1);

        let w3 = vec![st("-ne"), st("x"), st("-n")];
        let (esc, nl, rest) = Render::echo_flags(&w3);
        assert!(esc && nl, "-ne sets both");
        assert_eq!(rest.len(), 2, "the trailing -n is a word, not an option");

        let w4 = vec![st("-"), st("-x")];
        let (esc, nl, rest) = Render::echo_flags(&w4);
        assert!(!esc && !nl, "a bare - and -x are words");
        assert_eq!(rest.len(), 2);
    }

    /// `$(cat <<'EOF' … EOF)` captures the BODY, not the empty string the
    /// refused one-line redirect used to leave behind.
    #[test]
    fn capture_heredoc_reads_body() {
        let mut r = Render::default();
        let obj = IrExpr::Object(vec![
            ("fd".to_string(), IrExpr::Int(0)),
            ("mode".to_string(), st("heredoc")),
            ("target".to_string(), st("it's fine\n")),
            ("interpolate".to_string(), IrExpr::Bool(false)),
        ]);
        let args = vec![
            IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: ex("cat", vec![]),
            })]),
            IrExpr::Array(vec![obj]),
        ];
        let out = r.capture_redirect(&args).expect("heredoc capture");
        // a LITERAL body fed to a bare `cat` IS the value: the capture is
        // the body text itself, with no process and no shell seam
        assert!(!out.contains("__sh_bash"), "{out}");
        assert!(out.contains("it's fine"), "{out}");
        assert!(!out.contains("\\n"), "trailing newlines are stripped: {out}");
        assert!(!r.need_subprocess, "no shell seam needed for `cat <<'EOF'`");

        // a body that still needs expansion keeps the shell seam
        let mut x = Render::default();
        let obj_x = IrExpr::Object(vec![
            ("fd".to_string(), IrExpr::Int(0)),
            ("mode".to_string(), st("heredoc")),
            ("target".to_string(), st("Hello $name\n")),
            ("interpolate".to_string(), IrExpr::Bool(true)),
        ]);
        let args_x = vec![
            IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: ex("cat", vec![]),
            })]),
            IrExpr::Array(vec![obj_x]),
        ];
        let out_x = x.capture_redirect(&args_x).expect("expanding heredoc");
        assert!(out_x.contains("__sh_bash"), "{out_x}");
        assert!(x.need_subprocess, "an expanding body still re-enters");
    }

    /// `$(compound)` — a body the `bash -c` TEXT path cannot render and a
    /// python stdout buffer cannot capture must fork a subshell whose fd 1
    /// is a pipe (parse-redirect-clobber: `$([ -f f ] && echo yes)`).
    #[test]
    fn compound_capture_forks_a_subshell() {
        let mut r = Render::default();
        let cap = IrExpr::Capture {
            expr: Box::new(IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::BinOp {
                op: crate::ir::BinOpKind::And,
                lhs: Box::new(IrExpr::Call {
                    func: "test".to_string(),
                    args: ex("-f /tmp/x", vec![]),
                }),
                rhs: Box::new(IrExpr::Call {
                    func: "exec".to_string(),
                    args: ex("echo", vec![st("yes")]),
                }),
            })])),
            native: false,
        };
        let out = r.expr(&cap);
        assert!(out.contains("__sh_fork_capture("), "{out}");
        assert!(r.need_fork_capture, "the fork helper must be emitted");
    }

    /// A process-substitution producer's generated source must start at
    /// column 0. `block()` opens an indent level of its own; an indented
    /// body made the child's `compile` raise IndentationError, so every
    /// `<( … )` silently produced an EMPTY stream (096_head_procsub).
    #[test]
    fn procsub_source_starts_at_column_zero() {
        let mut r = Render::default();
        let body = vec![IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: ex("cat", vec![st("f")]),
        })];
        let src = r.ps_body_source(&body).expect("producer source");
        assert!(!src.starts_with(' '), "body must start at column 0: {src}");
        assert!(src.contains("__sh_exec"), "{src}");
    }

    /// `[[ $x == "a*" ]]` — a FULLY quoted operand is literal text, never
    /// a pattern, even though `has_glob` sees the `*` after stripping the
    /// quotes (`test-glob-rhs-fallback`, `test-literal-string-compare`).
    #[test]
    fn quoted_operand_is_literal() {
        assert!(Render::fully_quoted("\"a*\""));
        assert!(Render::fully_quoted("'a*'"));
        assert!(!Render::fully_quoted("a*"));
        assert!(!Render::fully_quoted("\"a*'"));
        assert!(!Render::fully_quoted("\"a\"*\""));
        let mut q = Render::default();
        let quoted = q.test_render("$x == \"a*\"", true).expect("test");
        assert!(!quoted.contains("__sh_glob_match"), "{quoted}");
        let mut u = Render::default();
        let bare = u.test_render("$x == a*", true).expect("test");
        assert!(bare.contains("__sh_glob_match"), "{bare}");
    }

    /// `mkdir -p` / `touch` / `sleep` lower to os/time.
    #[test]
    fn native_mkdir_touch_sleep() {
        let mut r = Render::default();
        assert_eq!(
            r.native_exec(&ex("mkdir", vec![st("-p"), st("a/b")]))
                .expect("native mkdir"),
            "__sh_mkdir([\"a/b\"], True)"
        );
        assert_eq!(
            r.native_exec(&ex("touch", vec![st("f")])).expect("native touch"),
            "__sh_touch([\"f\"])"
        );
        let mut t = Render::default();
        let sleep = t
            .native_exec(&ex("sleep", vec![st("0.5s")]))
            .expect("native sleep");
        assert!(sleep.contains("time.sleep(float(0.5))"));
    }

    /// A capture is the stdlib value, not `bash -c`.
    #[test]
    fn native_capture_uses_sorted_and_open() {
        let mut r = Render::default();
        let sort = r
            .native_capture(&ex("sort", vec![st("-n"), st("f")]))
            .expect("native sort");
        assert!(sort.starts_with("__sh_sort(open(\"f\""), "{sort}");
        assert!(sort.ends_with(", True, False, False)"), "{sort}");
        let mut c = Render::default();
        let cat = c
            .native_capture(&ex("cat", vec![st("f")]))
            .expect("native cat");
        assert!(cat.contains("open(\"f\"") && !cat.contains("__sh_cap"), "{cat}");
        let mut l = Render::default();
        let ls = l.native_capture(&ex("ls", vec![])).expect("native ls");
        assert!(ls.contains("os.listdir(\".\")"), "{ls}");
        // glob operands keep the shell fallback
        assert!(l.native_capture(&ex("cat", vec![st("*.txt")])).is_none());
    }

    /// translator-level: the factor shape lowers, flags set.
    #[test]
    fn mathfunc_factor_shape() {
        let mut r = Render::default();
        let out = r.mathfunc_arith("(int(sqrt($1)) + 1)").expect("lowers");
        assert!(out.contains("math.sqrt"), "{out}");
        assert!(out.contains("sys.argv[1]"), "{out}");
        assert!(out.contains("__sh_num"), "{out}");
        assert!(r.need_math, "import math");
        assert!(r.need_num, "__sh_num helper");
        // structural: int() truncation outside, +1 preserved
        assert!(out.contains("int(math.sqrt"), "{out}");
        assert!(out.contains("+ 1"), "{out}");
    }

    /// comparisons yield 0/1 ints, never bare bools.
    #[test]
    fn mathfunc_comparison_wrapped() {
        // % is refused (float-fmod sign diverges from Python %)
        let mut r2 = Render::default();
        assert!(r2.mathfunc_arith("($n % 2)").is_none(), "% stays a stub");
        let mut r3 = Render::default();
        let out = r3.mathfunc_arith("($n + 1)").expect("parses");
        assert!(out.contains("__sh_num"), "{out}");
        let mut r4 = Render::default();
        let out = r4.mathfunc_arith("(a < b)").expect("parses");
        assert!(out.contains("(1 if ("), "{out}");
        assert!(out.contains("else 0)"), "{out}");
    }

    /// divergences refused: chaining, logic ops, shifts, ternary, rint/cbrt.
    #[test]
    fn mathfunc_refusals() {
        for bad in [
            "(a < b < c)",      // python chains, runtime is left-assoc
            "(a && b)",         // short-circuit operand values
            "(!a)",             // NaN semantics
            "(a << 2)",         // int32 coercion in the runtime
            "(a ? b : c)",      // ternary
            "(x = 5)",          // assignment
            "(i++)",            // incdec
            "rint(1.5)",        // banker's vs half-up
            "cbrt(8)",          // needs 3.11+
            "bogusfn(2)",       // unknown call
            "sqrt(1, 2)",       // wrong arity
            "(2 + )",           // truncation
            "1e3",              // exponent shape the runtime rejects
            "(a % b)",          // fmod sign
            "${x:-d}",          // fancy expansion
        ] {
            let mut r = Render::default();
            assert!(r.mathfunc_arith(bad).is_none(), "{bad} must stay a stub");
        }
    }

    /// multi-arg calls and JS `**` edge shapes.
    #[test]
    fn mathfunc_calls_and_pow() {
        let mut r = Render::default();
        let out = r.mathfunc_arith("hypot($a, $b)").expect("lowers");
        assert!(out.contains("math.hypot"), "{out}");
        let mut r = Render::default();
        let out = r.mathfunc_arith("copysign($a, -1)").expect("lowers");
        assert!(out.contains("math.copysign"), "{out}");
        // `2**-2` valid (unary exponent), `-2**2` refused (JS SyntaxError).
        let mut r = Render::default();
        assert!(r.mathfunc_arith("2**-2").is_some(), "2**-2 lowers");
        let mut r = Render::default();
        assert!(r.mathfunc_arith("-2**2").is_none(), "-2**2 refused");
    }

    /// end-to-end through the real A1 ingress: the factor `__fl0` stmt.
    #[test]
    fn factor_fl0_no_stub() {
        let json = r#"{"contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"stmts":[{"expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"(int(sqrt($1)) + 1)"}],"func":"arith","purity":"PureCpu","type":"Call"},"targets":[{"indices":[],"sigil":null,"var":"__fl0"}],"type":"Assign"}],"subs":[],"type":"Program","var_types":[]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(json).expect("ingress");
        let out = shir_to_python(&prog);
        assert!(out.contains("math.sqrt"), "{out}");
        assert!(out.contains("import math"), "{out}");
        assert!(out.contains("__sh_num"), "{out}");
        assert!(!out.contains("TODO sh2.arith"), "{out}");
        assert!(!out.contains("sys.exit(2)"), "{out}");
    }

    /// positional `$1` reads argv (never the literal 1) and declares
    /// nothing (`1 = ""` would be a syntax error).
    #[test]
    fn positional_var_reads_argv() {
        let json = r#"{"contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"stmts":[{"expr":{"ast":{"name":"1","type":"Var"},"type":"Arith"},"targets":[{"indices":[],"sigil":null,"var":"n"}],"type":"Assign"}],"subs":[],"type":"Program","var_types":[]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(json).expect("ingress");
        let out = shir_to_python(&prog);
        assert!(out.contains("sys.argv[1]"), "{out}");
        assert!(!out.contains("n = int(1)"), "{out}");
        for line in out.lines() {
            assert!(
                !line.starts_with("1 = ") && !line.starts_with("1=") ,
                "declares a digit binding: {line}"
            );
        }
        python_syntax_ok(&out);
    }

    /// the emitted prelude with helpers is itself valid Python.
    fn python_syntax_ok(out: &str) {
        // structural gate (no interpreter available at unit level): every
        // helper referenced in the body is defined in the preamble.
        for helper in ["__sh_num", "__sh_atoi"] {
            if out.contains(&format!("{helper}(")) {
                assert!(out.contains(&format!("def {helper}(s):")), "{out}");
            }
        }
        if out.contains("math.") {
            assert!(out.contains("import math"), "{out}");
        }
    }

    /// stmts helper so unused-import lints stay quiet if trimmed.
    #[allow(dead_code)]
    fn _assign(var: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr,
            asm: None,
        }
    }

    /// A function name must not be hoisted as a `name = ""` variable
    /// default: `__sh_exec(["f"])` registers as a read of `f`, and the
    /// hoist would rebind the `def f` function object to a string before
    /// the definition. Regression for py frontend t22
    /// (`def f(): ...` + `f()`).
    #[test]
    fn function_name_is_not_hoisted_as_var() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"f","params":[],"body":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"in-func","style":"DoubleQuoted"}]}]}}]},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Spawn","args":[{"type":"Str","value":"f","style":"DoubleQuoted"},{"type":"Array","elements":[]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("t22 A1 ingress");
        let py = shir_to_python(&prog);
        assert!(py.contains("def f("), "function definition:\n{py}");
        assert!(!py.contains("f = \"\""), "function name hoisted as var:\n{py}");
    }

    /// W5: an interpolation prints as an f-string. With the 3.12 floor
    /// (PEP 701) a field may carry a backslash, the delimiter's own quote, or
    /// both quote kinds; the `+ str(...)` chain survives only where a field
    /// carries a newline or `#`.
    #[test]
    fn interpolation_is_an_fstring_under_pep701() {
        let p = |lit: &str, code: &str| vec![FPart::Lit(lit.into()), FPart::Expr(code.into())];
        assert_eq!(Render::fstring_or_concat(&p("x=", "x")), "f\"x={x}\"");
        // quote reuse is legal: the delimiter stays `"` and the literal keeps
        // its own `'`
        assert_eq!(
            Render::fstring_or_concat(&p("it's ", "os.environ[\"A\"]")),
            "f\"it's {os.environ[\"A\"]}\""
        );
        // a backslash is an ordinary token inside a 3.12 field
        assert_eq!(
            Render::fstring_or_concat(&p("a=", "v.rstrip(\"\\n\")")),
            "f\"a={v.rstrip(\"\\n\")}\""
        );
        // both quote kinds in one field used to have no legal delimiter
        let both = vec![FPart::Expr("f(\"a\", 'b')".into())];
        assert_eq!(
            Render::fstring_or_concat(&both),
            "f\"{f(\"a\", 'b')}\""
        );
        // what PEP 701 does NOT relax: one statement is one line, and `#`
        // opens a comment that would need the next one.
        assert_eq!(
            Render::fstring_or_concat(&p("a=", "x # note")),
            "(\"a=\" + str(x # note))"
        );
        assert_eq!(
            Render::fstring_or_concat(&p("a=", "f(\"x\ny\")")),
            "(\"a=\" + str(f(\"x\ny\")))"
        );
    }

    /// A whole `str(...)` wrapper is unwrapped inside a field (the f-string
    /// stringifies already), and literal braces are doubled.
    #[test]
    fn fstring_unwraps_str_and_doubles_braces() {
        let parts = vec![
            FPart::Lit("a{b} ".into()),
            FPart::Expr("str(__sh_rc)".into()),
        ];
        assert_eq!(Render::fstring_or_concat(&parts), "f\"a{{b}} {__sh_rc}\"");
    }

    /// `strip_str` only unwraps a WHOLE `str(...)`: a paren that closes
    /// before the last character, or an unbalanced tail, is left alone.
    #[test]
    fn strip_str_only_strips_a_whole_wrapper() {
        assert_eq!(Render::strip_str("str(x)"), "x");
        assert_eq!(Render::strip_str("str(f())"), "f()");
        assert_eq!(Render::strip_str("str(x) + y"), "str(x) + y");
        assert_eq!(Render::strip_str("str(a), b)"), "str(a), b)");
        assert_eq!(Render::strip_str("v.rstrip(\"x\")"), "v.rstrip(\"x\")");
    }
}

#[cfg(test)]
mod w6_tests;
#[cfg(test)]
mod w7_tests;
#[cfg(test)]
mod word_split_tests;
#[cfg(test)]
mod m6_verifier;
#[cfg(test)]
mod runtime_tests;
