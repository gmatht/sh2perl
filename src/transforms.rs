//! Worker-submitted IR transforms (core-requests/transforms/*.rs).
//!
//! The estree worker is the single owner of the shared core. Secondary
//! workers (backends + frontends) escalate core needs via
//! `core-requests/` — the strongest form is a CONCRETE IR transform: a
//! self-contained `.rs` module that the estree worker compiles into this
//! crate, then judges by (compile + corpus + metric), bisecting on the
//! corpus to blame a transform that regresses it.
//!
//! Each transform is a `fn(&mut Vec<IrStmt>) -> bool` (returns whether it
//! changed anything). They are gated at RUNTIME by the `SH2_TRANSFORMS`
//! env var (comma-separated names; empty/unset = ALL registered), so the
//! estree worker compiles the crate once (all transforms registered) and
//! bisects by setting `SH2_TRANSFORMS=first-n` — no rebuild per step.

use crate::ir::IrStmt;

pub type TransformFn = fn(&mut Vec<IrStmt>) -> bool;

// ── Per-backend transform selection (PLAN §11.12) ─────────────────────
// The shared crate runs `transforms::apply()` for every backend (the §11
// gating note). This is the missing per-backend enable/disable: a
// thread-local "current target" set by the CLI entry, consulted by
// `transform_applies`. Default (unset target, or a transform with no
// restriction) = the transform applies to every backend — the historical
// behavior, so existing transforms are unaffected and the corpus gate
// stays green. A backend-specific transform (e.g. a node-lowering that
// only some backends want) declares its target set here.
use std::cell::RefCell;

thread_local! {
    static CURRENT_TARGET: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Set the current target backend for the duration of a pipeline run.
/// `None` (unset) = every transform applies (the historical default).
pub fn set_target(t: Option<&str>) {
    CURRENT_TARGET.with(|c| *c.borrow_mut() = t.map(|s| s.to_string()));
}

/// The current target backend, if the CLI set one.
pub fn target() -> Option<String> {
    CURRENT_TARGET.with(|c| c.borrow().clone())
}

/// Does the transform `name` apply to the current target backend?
/// Default: every backend. A backend-specific transform declares its
/// target set here (e.g. a node-lowering that only C/JS want, so the
/// shell-like backends never see the rich nodes — the "solve" idea).
/// RETIRED NAMES. `fbdev-gpu-hexrun` claimed the GPU/verb channel the device
/// no longer has (fb_gpu.c has no swapchain, and the transform never touched
/// it: it emits a shared `RepeatStr`). The transform is `fbdev-hexrun`; the
/// old spelling is REFUSED with a diagnostic rather than mapped onto the
/// replacement — a deprecated name that quietly selects the new pass is how
/// a renamed channel keeps looking alive.
fn retired_name(name: &str) -> Option<&'static str> {
    match name {
        "fbdev-gpu-hexrun" => Some("fbdev-hexrun"),
        _ => None,
    }
}

/// One diagnostic per retired spelling selected by `SH2_TRANSFORMS`.
///
/// The DRIVERS print these before any cache lookup: a cached render reuses
/// an artifact and runs no transform, so a diagnostic emitted from `apply`
/// disappeared on the second invocation — a configuration refusal must not
/// depend on cache state. The text is unchanged.
pub fn retired_selection_diagnostics() -> Vec<String> {
    let raw = std::env::var("SH2_TRANSFORMS").unwrap_or_default();
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| {
            retired_name(s).map(|new| {
                format!("sh2: `{s}` is retired; use `{new}` (the pass does not run under the old name)")
            })
        })
        .collect()
}

pub fn transform_applies(name: &str) -> bool {
    if retired_name(name).is_some() {
        return false;
    }
    // The target-specific transforms are a list of EXCLUSIONS ("only for
    // c", "code-generating backends only"), so their historical reading of
    // an UNSET target is "every transform applies". An A1-ingress caller
    // that never set the target (otranspilerl's `render`) therefore ran the
    // C-only rewrites for EVERY backend, and what the ingress produced
    // depended on whatever happened to be linked into the binary.
    // `otranspilerl::with_target` binds the target for each render call;
    // this switch pins the old behaviour for an A/B measurement
    // (SH2_TARGET_UNSET_ALL=0 = the unset target excludes, as `set_target`
    // documents).
    if std::env::var("SH2_TARGET_UNSET_ALL").as_deref() == Ok("0") {
        return match target() {
            // the unset target is the byte-pinned embed/A1-export path: no
            // backend-specific rewrite applies
            None => false,
            // capture-node-fold and text-ops list an EXPLICIT target set that
            // omits `shir`; every other arm (including `sh`/`glsl`) applies
            Some(t) => match name {
                "capture-node-fold" => matches!(
                    t.as_str(),
                    "c" | "js" | "estree" | "perl" | "go" | "rs" | "rust" | "zig" | "java" | "python" | "sh" | "glsl" | "glslv"
                ),
                "text-ops" => crate::transforms::planner::emits_renderable_nodes(&t),
                // str-chop-cursor EMITS FieldGrab/FieldStrip — C renders
                // them today; a backend accepts the offer by adding the
                // two render arms and its target here (§11 marketplace;
                // split-in-place's Ext(Split) precedent).
                "str-chop-cursor" => matches!(t.as_str(), "c"),
                // str-splice-fold EMITS StrSplice — C's capacity-guarded
                // store arm consumes it today (same §11 offer).
                "str-splice-fold" => matches!(t.as_str(), "c"),
                // fbdev-hexrun EMITS the shared RepeatStr node. Every
                // backend renders RepeatStr already; the C target is where
                // the device-side `_sh_repeat_v` dispatch lives (and the
                // only target whose rasterizer this pass was written for).
                "fbdev-hexrun" => matches!(t.as_str(), "c"),
                // fbdev-frame EMITS fb_frame/fb_frame_b Call nodes; only the
                // C backend renders those in-process (fb_call_opt).
                "fbdev-frame" => matches!(t.as_str(), "c"),
                // not-identity-flip: rust only (the Perl Eq/Ne
                // asymmetry — not_identity's module doc).
                "not-identity-flip" => matches!(t.as_str(), "rs" | "rust"),
                _ => !matches!(
                    (name, t.as_str()),
                    ("text-ops-planner", "sh" | "zsh" | "fish" | "glsl" | "glslv" | "shir")
                        | ("fbdev-frame", _)
                        | ("split-in-place", _)
                        | ("case-lowering", "sh" | "zsh" | "fish" | "glsl" | "glslv" | "shir")
                ),
            },
        };
    }
    match name {
        // text-ops-planner (the "solve" idea): only the backends that want
        // the rich node compositions run it. The shell-like backends (sh,
        // glsl) never see the rich nodes — they keep the original command
        // (or the existing text_ops lowering). Unset target = every
        // transform applies (historical default).
        "text-ops-planner" => matches!(
            target().as_deref(),
            Some("c" | "js" | "estree" | "perl" | "go" | "rs" | "zig" | "java" | "python")
        ),
        // text-ops EMITS the rich Ext nodes (FieldExtract/RegSub/...). A
        // backend whose manifest declares none of them would receive a node
        // it cannot render — worse than the original command, which every
        // backend already handles natively. So the transform is gated by
        // the SAME manifest the §11.12 planner reads: the core declines to
        // emit what the target cannot consume (the "or get the core to
        // lower them to supported nodes" half of the node contract). An
        // UNSET target keeps the historical behaviour (every backend).
        "text-ops" => match target() {
            None => true,
            Some(t) => crate::transforms::planner::emits_renderable_nodes(&t),
        },
        // fbdev-hexrun rewrites the rasterizer's run build into the
        // shared RepeatStr node. C-only (the "hexstring row generation"
        // mission slice): the other backends keep the builder call
        // verbatim, which is this pass's fallback.
        "fbdev-hexrun" => matches!(target().as_deref(), Some("c")),
        // fbdev-frame EMITS fb_frame/fb_frame_b Call nodes. Only the C
        // backend renders those in-process (fb_call_opt); every other
        // backend would route them to a shell-out, worse than the file
        // write fallback. Explicit `c` target only.
        "fbdev-frame" => matches!(target().as_deref(), Some("c")),
        // split-in-place emits Ext(Split{in_place}) — only the C backend
        // consumes the flag today (its for-in-split arm tokenizes the
        // var's own buffer instead of copying). Unset target must NOT run
        // it: the embed/Carp test pins fragment output with the target
        // unset, and the other backends' IR must stay byte-stable (the
        // PENDING note this replaces; target gating is the fbdev-frame
        // precedent that resolves the regressing test).
        "split-in-place" => matches!(target().as_deref(), Some("c")),
        // str-chop-cursor: the front-chop pair → one O(1) cursor, emitting
        // the shared FieldGrab/FieldStrip nodes. Only the C renderer has
        // the two arms today (text-ops/split-in-place precedent — the
        // core declines to emit nodes the target cannot consume).
        "str-chop-cursor" => matches!(target().as_deref(), Some("c")),
        // str-splice-fold: the two-slice Interpolate → the shared
        // StrSplice node (the per-pixel row splice in MIMEcroft's
        // rasterizer). Only the C renderer has the value + capacity-
        // guarded store arms today (str-chop-cursor precedent — a backend
        // accepts the §11 offer by adding its arms and its name here).
        "str-splice-fold" => matches!(target().as_deref(), Some("c")),
        // not-identity-flip: the ¬(a OP b) → flipped-OP rewrite, only
        // where the renderer's operator pairs are EXACT complements.
        // Verified rust: `==`/`!=`, `<`/`>=`, and the `Ne(X,"")`
        // empty-string idiom `!({X}).is_empty()` (whose double wrap was
        // the measured 12-file `!(!(` residue). Perl renders Eq as
        // NUMERIC `==` and Ne as STRING `ne` — flipping there turned a
        // correct `!(x ne "")` into a wrong `x == ""` (4 corpus
        // regressions: double-equals-in-test, test-expr-true,
        // heredoc-binary-data, tty-cmdsub). Refuse > guess: other
        // targets keep their Not until their pairs are verified.
        // Unset target (the byte-pinned embed/A1 path) does not run it.
        "not-identity-flip" => matches!(target().as_deref(), Some("rs" | "rust")),
        // case-lowering: the shared Case→if/elif string-test lowering.
        // Code-generating backends only — the shell-family targets
        // (sh/zsh/fish) render `case…esac` natively and idiomatically,
        // and an UNSET target or `shir` is the byte-pinned embed/A1-export
        // path where every rewrite is refused (split-in-place precedent).
        "case-lowering" => matches!(
            target().as_deref(),
            Some("c" | "js" | "estree" | "perl" | "go" | "rs" | "rust" | "zig" | "java" | "python")
        ),
        // capture-node-fold: `Call { "capture", [Arrow] }` → the
        // first-class `Capture` node. Both forms render in every backend
        // (est/c convert the node BACK to the call form; perl's node arm
        // is a strict superset of the call arm; sh's is documented
        // identical plus an idiom lift), so every CODEGEN target wants
        // it — and an UNSET target or `shir` is the byte-pinned
        // embed/A1-export path that must stay verbatim (case-lowering
        // precedent).
        "capture-node-fold" => matches!(
            target().as_deref(),
            Some("c" | "js" | "estree" | "perl" | "go" | "rs" | "rust" | "zig" | "java" | "python" | "sh" | "glsl" | "glslv")
        ),
        _ => true,
    }
}

pub mod arith_forms;
pub mod arith_cmdsub; // py-only: `$( … )` inside `$(( … ))` text -> Capture argument
pub mod typeset_attrs; // `typeset -i VAR` integer attribute → later assignments become arith()
pub mod arith_identity; // OFFER (core-requests/transforms/offered/arith-identity)
pub mod not_identity; // not-identity: fold double negation `!(!x)` → `x` (duplicated-consistent Nots only)
pub mod const_str_cmp_fold; // const-str-cmp-fold: literal-vs-literal Eq/Ne → Bool (glob-metachar-free RHS only)
pub mod arith_normalize; // frontend-shape normalisation (`0 - X` → `-X`); run by ingress, not the env-gated registry
pub mod array_len_fold; // OFFER core-requests/transforms/offered/array-len-fold.rs: `${#arr[@]}` → arrayLen(arr)
pub mod slice_identity; // OFFER core-requests/transforms/offered/slice-identity.rs: `${v:0}`/`${v:}` → the plain read param("", v)
pub mod default_empty_fold; // OFFER: `${v:-}`/`${v-}` (empty default) → the plain read param("", v); retires the per-backend "value or default" conditional
pub mod affix_strip_fold; // OFFER: magic-free literal `${v#lit}`/`${v%lit}` → the shared AffixStrip node (retires the glob/regex strip helper on rust/go/java)
pub mod str_chop_cursor; // OFFER: front-chop `${s%%D*}`/`${s#*D}` series → shared FieldGrab/FieldStrip cursor nodes (C-target until others accept)
pub mod str_splice_fold; // OFFER: the `${b:0:$o}${repl}${b:$k}` two-slice Interpolate → the shared StrSplice node (C-target: capacity-guarded fused store until others accept)
pub mod builtin;
pub mod inline_pure_fns; // marketplace offer (estree-20260813-182431) // core-requests/shir-builtin-op: exec(cmd∈builtins) → the native `builtin` op
pub mod isolate_accumulate; // loop-private temp inlining (single-accumulate isolation)
pub mod grep_o; // `grep -o PAT` → the generic grepMatches(text, pattern, flags) op
pub mod grep_pcre; // `grep -P 'PCRE'` → portable `grep -E 'ERE'` (lookbehind absorbed + var patterns reduced; refuse>guess)
pub mod cat_read; // `cat [-n] FILE` → ForEachLine streaming loop (native in every backend)
pub mod cat_heredoc; // `cat <<'EOF'` (literal body) → a native Output print (retires the `bash -c` spawn; output-line-fold then makes it a line print)
pub mod process_subst;
pub mod ternary_desugar; // C frontend's `ternary(cond,a,b)` call → backend-neutral Ternary + test-call (non-estree backends)
pub mod method_lowerings; // OFFER: `getVar(N).abs()` → ternary; statement `getVar(N).reverse()` → setVar(N, arrayItems(N).reverse())
pub mod seq_range_for; // worker-submitted: `for i in $(seq A B)` → native numeric range loop
/// Registered transforms. The estree worker APPENDS entries here (and a
/// `pub mod <name>;` above) when a worker-submitted transform is accepted
/// into the crate. Each entry is (name, transform_fn).
pub mod shir_pipeline_native;
pub mod brace_fold; // OFFER core-requests/transforms/offered/brace-fold.rs: literal brace call → its word LIST in list positions
pub mod interp_fold; // `Interpolate([Lit(s)])` → `Str(s)` — canonical single-literal words for every backend
pub mod dead_fn_elim; // generic: remove never-referenced shell functions
pub mod fs_lift; // file PREDICATES (`-ef`/`-nt`/`-ot`/`-N`) → fs.* nodes
pub mod text_filter_lift; // static text pipelines (`echo|wc`, `seq|head`, `cat|uniq`) → TextFilter
pub mod fs_cmd_lift; // rm/mkdir/touch STATEMENTS → the shared FsCommand node
pub mod text_ops; // common shell commands → semantic IR nodes (cut/tr/sed/head/tail/wc)
pub mod type_query; // `type NAME` → the answer for program-defined functions / true builtins
pub mod text_ops_planner; // the "solve" idea, observable: wc -l lowers per-backend by manifest (opt-in)
pub mod planner; // backend node manifests + core solver (the "solve" idea, docs/shir-primitives.md)
pub mod sub; // placeholder so the module compiles with an empty registry
pub mod sync_ok_loops; // worker-submitted: loop sync/batch verdicts (analysis-only; the renderer hooks read them)
pub mod shir_native_stmt; // worker-submitted: redirect/herestring/test-chain shapes → native stmt forms
pub mod stray_reserved_word; // a command named `)` / `}` is a bash syntax error → abort (exit 2), keeping the prefix
// New transforms merged from the workspace (core-requests/transforms/done).
pub mod background_decide; // `&` background → THREAD/FORK class (analysis; feeds renderer hooks)
pub mod bc_float_clean; // strip redundant `+ 0.0` before `echo … | bc` (native float emulation)
pub mod direct_calls; // `v=$(sq 3)` of a defined pure-output fn → in-process Capture{Call}
pub mod escape_classes; // per-var STORE requirement census (feeds escape/hoist analyses)
pub mod for_recovery; // counter-while → native For recovery
pub mod fuse_fill_consume; // fill+consume loop fusion with RHS forwarding
pub mod function_purity; // function-level side-effect classes by call-graph fixpoint
pub mod hud_threadable; // pure HUD producers (fb_rect/fb_overlay/… only, no shared state)
pub mod i32_provable;
pub mod f32_narrow; // binary32-exact float verdicts (cdef-float proofs)
pub mod const_capture_fold;
pub mod capture_node_fold; // `Call { "capture", [Arrow] }` → the first-class `Capture` node (shared; metric + perl native-capture paths)
pub mod text_capture_fold; // constant `$(echo …)` in raw test/param/arith text → its literal output
pub mod const_status_cond; // a `true`/`false`/`:` COMMAND in condition position → a constant cond + the command as the body's/branch's first statement (the `while true` fork-per-iteration, and the stale-`$CHILD_ERROR` condition it left behind)
pub mod const_condition_elim;
pub mod copy_propagation;
// Both of these README their own offer (name/prereqs/invariant/scope) and
// carry tests that pass, but neither is registered with any backend: adding
// the module makes them compile and testable, it does NOT make them run.
// Registration is the marketplace's call (PLAN §11), not a side effect of a
// build fix. They were unreachable-and-untested until 2026-11-09 because the
// `mod` lines were never written, which also meant their Verus models could
// not execute a single pin.
pub mod exec_call_fold; // OFFER core-requests: payload-free `Exec` in a command carrier → the `exec` call spelling
pub mod interp_lit_merge; // OFFER core-requests: frozen-literal `Interpolate` part → `Lit`, adjacent `Lit`s merge
pub mod counted_while_forinit;
pub mod counted_arith_forinit; // structured-Arith counted while → ForInit (frontend shapes)
pub mod append_to_store; // counted-loop `a = append(a,v)` → `a[i] = v` (frontend shapes)
pub mod dead_store_elim;
pub mod div_mod_pow2;
pub mod hoist_loop_invariants;
pub mod merge_init_assignments;
pub mod redundant_store_elim;
pub mod string_accumulator;
pub mod test_simplification;
pub mod else_if_flatten; // an `else` whose only statement is an `If` IS an `elif` — flatten it
pub mod test_lowering; // glob-affix `[[ ]]` tests → strHasPrefix/strHasSuffix/contains (polyfill speedup, CROSS_BACKEND_RUNTIME.md §8.1)
pub mod case_lowering; // all-static `case` dispatch → if/elif chain over the same shared primitives (generalises the estree try_native_case lowering to every backend)
pub mod echo_return; // pure-output "echo a value and return" functions → fnValue value-returning convention (CROSS_BACKEND_RUNTIME.md §8.3)
pub mod loop_return_lift; // echo+return inside a loop → flag+break (makes strContainsAny/line_at echo-return-eligible)
pub mod unreachable_after_exit; // PROVABLY-32-bit arith annotations
pub mod split_set; // set[int] → small ∪ big partitions (runtime routing; speed-class, SH2_SPLIT_SETS)
pub mod fbdev_hexrun; // run-builder call → RepeatStr (the hexstring row generation; C target only)
pub mod fbdev_frame; // a whole frame written to /dev/fb0 → fb_frame / fb_frame_b (C target only)
pub mod loop_int_lift; // OFFER: an Int-typed loop var over a literal decimal list takes Int elements (typed entry only)


pub fn all() -> Vec<(&'static str, TransformFn)> {
    vec![
        ("stray-reserved-word", stray_reserved_word::transform),
        ("shir-pipeline-native", shir_pipeline_native::transform),
        // brace-fold: expand a LITERAL brace call to its word list, in
        // list positions only — runs early so const-capture-fold can
        // cascade over the spliced literal words in the same pass.
        ("brace-fold", brace_fold::transform),
        // interp-fold: a quoted word that never needed wrapping
        // (`Interpolate([Lit(s)])`) → the plain `Str` it always was —
        // one canonical shape every backend renders without a
        // concat/format wrapper and every Str-keyed fold can match.
        // Runs early (right behind brace-fold splices literal words).
        ("interp-fold", interp_fold::transform),
        ("dead-fn-elim", dead_fn_elim::transform),
        // (name, <name>::transform) — estree worker adds entries here
        ("inline-pure-fns", inline_pure_fns::inline_pure_fns),
        ("sync-ok-loops", sync_ok_loops::transform),
        ("seq-range-for", seq_range_for::transform),
        ("grep-o", grep_o::transform),
        ("grep-pcre", grep_pcre::transform),
        ("cat-read", cat_read::transform),
        // cat-heredoc: `cat <<'EOF' … EOF` with no operands is a pure
        // print of the body — an Output, not a bash -c per heredoc.
        // Registered BEFORE output-line-fold so the body's trailing \n
        // folds into `newline: true` in the same pass (println!).
        ("cat-heredoc", cat_heredoc::transform),
        // `type NAME` for a function THIS program defines (or a true shell
        // builtin) → its answer; the eval-inliner re-runs it after Fix 7
        // splices eval'd functions in (perl_generator_fixed).
        ("type-query", type_query::transform),
        // process substitution: the estree corpus path never reaches this
        // (estree.rs transform_cmd rewrites `<(...)` pre-IR) — it serves
        // the --shir export and the A1 ingress (frontend-emitted JSON).
        ("process-subst", process_subst::transform),
        ("arith-forms", arith_forms::transform),
        // arith-identity: identities on NON-literal operands
        // (`$((x+0))` → `x`). Domain-gated inside (int_domain): the
        // full shell-integer rules when the source is the bash family
        // or unset (the shell pipeline), the pinned float-exact subset
        // otherwise; operand-eliminating rules are never folded (see
        // the module doc).
        ("arith-identity", arith_identity::transform),
        // not-identity: `!(!x)` → `x` — the composed Not wraps the
        // parser/test-lowering layers leave behind (rust/js/c/perl all
        // render the nesting verbatim; 11 corpus files). Before
        // const-condition-elim so the flattened cond feeds it.
        ("not-identity", not_identity::transform),
        // not-identity-flip: the comparison flip half, TARGET-GATED to
        // rust in `transform_applies` — Perl's Eq renders numeric `==`
        // while Ne renders string `ne`, so the flip would invert
        // operand semantics there (not_identity's module doc).
        ("not-identity-flip", not_identity::transform_flip),
        ("array-len-fold", array_len_fold::transform), // `${#arr[@]}` slice spelling → the contract's arrayLen node
        // `${v:0}` / `${v:0:}` / `${v:}` is the WHOLE parameter — the offset
        // form reads the same value. Fold the zero-offset empty-length
        // param("slice") back to the plain read so every backend retires its
        // substring helper (`__sh_substr`/`shSubstr`/`substr($v,0)`/`cut`) and
        // copy-propagation sees a plain var read. REFUSE > GUESS: non-zero
        // offsets, any length (incl. "0"), and every indexed/positional/
        // indirect/array-list spelling are untouched.
        ("slice-identity", slice_identity::transform),
        // `${v:-}` / `${v-}` with an EMPTY default IS `${v}` for any
        // value of v — the "value or default" conditional is a no-op, so
        // every backend retires that branch (`if v.is_empty(){""}else{v}`
        // in Rust, the equivalent in Perl/JS/C/Go/Java/Zig/Python/Fish).
        // Nounset-safe: an unset-but-declared var holds "" and both forms
        // read it; a truly unknown name makes BOTH forms an unbound-variable
        // error, so the plain read is the same verdict. REFUSE > GUESS:
        // nounset set, non-plain names (arr[@], !p, #n, positional…),
        // non-empty defaults.
        ("default-empty-fold", default_empty_fold::transform),
        // str-chop-cursor: the `${s%%D*}`/`${s#*D}` front-chop series →
        // one absolute-offset cursor (shared FieldGrab/FieldStrip nodes,
        // O(1) per chop instead of re-scanning the consumed prefix — the
        // MIMEcroft demo's ~6.8 GB of strchr traffic). Runs EARLY so the
        // later analyses (copy-propagation, dead-store-elim, …) see the
        // new shape; target-gated in transform_applies (C only until a
        // backend adds its render arms), SH2_NO_STR_CHOP_CURSOR=1 for
        // the A/B perf gates.
        //
        // ORDER vs affix-strip-fold (measured): must run BEFORE it. The
        // fold's CutAt matches the same front-chop shapes and, running
        // first, stole every assignment-chain series from the cursor —
        // the fused `_sh_sset_field` store (find once, copy the field
        // with its known length) degraded to a two-step vbuf copy: +22%
        // instructions on the demo (8.907B → 10.880B, 5-run median).
        // The cursor takes the series it can fuse; the fold then folds
        // the LEFTOVER `param(...)` calls (isolated reads, refused
        // candidates) to CutAt, retiring their fnmatch strip helper.
        ("str-chop-cursor", str_chop_cursor::transform),
        // `${v#lit}` / `${v%lit}` with a MAGIC-FREE LITERAL pattern: a
        // literal matches exactly once, so shortest ≡ longest and the
        // strip removes at most one leading/trailing occurrence — the
        // shared AffixStrip node. rust/go/java retire their glob/regex
        // helper for it; other targets refuse (target-gated).
        // Star forms (`lit*`/`*lit`) → CutAt; runs AFTER str-chop-cursor
        // (order note above) — the cursor's Ext output is invisible to
        // this pass's `param(...)` match, so consumed shapes are simply
        // never seen here.
        ("affix-strip-fold", affix_strip_fold::transform),
        // str-splice-fold: `${b:0:$o}${repl}${b:$k}` (same-base slices,
        // prefix from 0, suffix to end) → ONE StrSplice node so the C
        // renderer can write the splice straight into the destination
        // buffer (capacity-guarded) instead of shuttling it through
        // 2 substring temps + a join + the store copy. Target-gated in
        // transform_applies (C only until a backend adds its arms);
        // SH2_NO_SPLICE=1 for the A/B perf gate. Runs here — after the
        // affix/chop folds that share the same var and before
        // copy-propagation/dead-store-elim, which then see ONE Ext expr
        // (its children() expose the slices for the walkers).
        ("str-splice-fold", str_splice_fold::transform),
        // `typeset -i VAR` marks VAR integer for the rest of the scope, so
        // later `VAR=EXPR` assignments must evaluate EXPR as arithmetic.
        // Bash semantics shared by every backend, so it lives in the shared
        // A1 channel and emits the neutral `arith` node each backend already
        // lowers — no renderer changes.
        ("typeset-attrs", typeset_attrs::transform),
        // native-stmt normalisation (fail-shir: perl shell-out elimination):
        // `echo args > file` → Block-wrapped exec (native select redirect),
        // empty herestrings → status exec, `test && echo || echo` → If.
        // NOTE: exec-to-builtin (shir-builtin-op-20260816) is NOT in the
        // ast_to_ir channel — the rewrite happens at the A1 EXPORT
        // (shir_json::shir_to_shir_json) so the analyses and every
        // exec-keyed renderer arm stay untouched; the exported contract
        // carries the op and the renderers erase/accept at entry.
        //
        // New transforms merged from the workspace (core-requests/transforms/done).
        // Analyses (escape-classes, function-purity, background-decide, i32-provable)
        // compute statics the renderer hooks read; direct-calls / for-recovery /
        // bc-float-clean make structural rewrites.
        ("background-decide", background_decide::transform),
        ("bc-float-clean", bc_float_clean::transform),
        ("direct-calls", direct_calls::transform),
        ("escape-classes", escape_classes::transform),
        ("for-recovery", for_recovery::transform),
        ("function-purity", function_purity::transform),
        ("hud-threadable", hud_threadable::transform),
        ("i32-provable", i32_provable::transform),
        ("f32-narrow", f32_narrow::transform),
        // fs-lift: `[ A -ef B ]` / `-nt` / `-ot` / `-N` → fs.* nodes. It
        // walks CONDITIONS too (text-ops lowers bodies only), and each lift
        // is gated on the target manifest.
        ("fs-lift", fs_lift::transform),
        // fs-cmd-lift: `rm`/`mkdir`/`touch` with plain literal words → ONE
        // FsCommand node (the Rust statement renderer draws it; no spawn).
        // Dynamic/glob words, unmodelled flags and empty operands keep the
        // exec call.
        ("fs-cmd-lift", fs_cmd_lift::transform),
        // text-filter-lift: a pipeline of STATIC text filters (`echo|wc`,
        // `seq|head`, `cat|uniq`, `echo|cut`, `echo|tee`) → one TextFilter
        // node. Refuses every flag/operand shape the node cannot spell.
        ("text-filter-lift", text_filter_lift::transform),
        ("text-ops", text_ops::transform),
        ("text-ops-planner", text_ops_planner::transform),
        // core-requests/transforms/done batch merge (12 orphaned submissions)
        ("const-capture-fold", const_capture_fold::transform),
        // capture-node-fold: the `Call { "capture", [Arrow] }` spelling →
        // the first-class `Capture` node. Both render (see the module
        // docs), but the call spelling is a sh2.* call site in the Metric
        // and the node carries Perl's native/shell-out-free render arms.
        ("capture-node-fold", capture_node_fold::transform),
        // text-capture-fold: the raw-text twins of const-capture-fold —
        // `[ "$(echo hello)" = hello ]` / `${v:-$(echo dflt)}` keep the
        // substitution as TEXT (no Capture node exists), so every
        // renderer re-derives it at render time (Perl: a
        // `__sh_pipe_capture('echo hello', "pipefail")` fork per operand;
        // estree: sh2.captureSync). Folds provably-constant substitutions
        // into the text; refuse>guess keeps everything else verbatim.
        ("text-capture-fold", text_capture_fold::transform),
        // const-status-cond runs right BEFORE const-condition-elim, which
        // then prunes the constant `if`s it leaves (`if 0 { C; T } else {
        // C; E }` → `{ C; E }`).
        ("const-status-cond", const_status_cond::transform),
        ("const-condition-elim", const_condition_elim::transform),
        ("copy-propagation", copy_propagation::transform),
        ("counted-while-forinit", counted_while_forinit::transform),
        ("counted-arith-forinit", counted_arith_forinit::transform),
        ("append-to-store", append_to_store::transform),
        ("dead-store-elim", dead_store_elim::transform),
        ("div-mod-pow2", div_mod_pow2::transform),
        ("hoist-loop-invariants", hoist_loop_invariants::transform),
        ("merge-init-assignments", merge_init_assignments::transform),
        ("redundant-store-elim", redundant_store_elim::transform),
        ("string-accumulator", string_accumulator::transform),
        ("test-simplification", test_simplification::transform),
        ("test-lowering", test_lowering::transform),
        // case-lowering runs right behind test-lowering: same primitive
        // vocabulary, the dispatch shape instead of the `[[ ]]` shape —
        // later passes (const-condition-elim, else-if-flatten, …) then
        // clean up the chain like any other If.
        ("case-lowering", case_lowering::transform),
        // not-identity, SECOND registration: test-lowering and
        // case-lowering run above the first one and mint new
        // `Not(Ne)` pairs via not_wrap (`-z X` → `Not(X ne "")`),
        // which every renderer then double-wraps (`!(!(X).is_empty())`
        // in rust — the measured 12-file `!(!(` residue). The early
        // registration feeds const-condition-elim; this late one folds
        // what the lowering layers produced. Pure, idempotent, same
        // SH2_TRANSFORMS gate for both entries.
        ("not-identity", not_identity::transform),
        ("not-identity-flip", not_identity::transform_flip),
        // const-str-cmp-fold: a comparison whose BOTH operands are
        // frozen literals is decidable now — fold to Bool so rust's
        // `const_cond_truth` drops the dead branch at render and the
        // other backends emit a literal `if (0)`. Runs here (after
        // case-lowering) because that is where the literal-subject
        // `Eq` chains appear — `apply()` walks the list exactly once.
        ("const-str-cmp-fold", const_str_cmp_fold::transform),
        // else-if flattening: `else { if c { … } }` → `elsifs`. Purely
        // structural; run before the backends so every renderer sees the
        // chain in the one shape it already handles.
        ("else-if-flatten", else_if_flatten::transform),
        ("loop-return-lift", loop_return_lift::transform),
        ("echo-return", echo_return::transform),
        ("unreachable-after-exit", unreachable_after_exit::transform),
        // fuse-fill-consume: covering array-fill + same-space consumer
        // → forwarded single loop (no materialization). Runs LAST: it
        // matches final ForInit shapes (after for-recovery / seq-range-for
        // / counted-while-forinit) and only deletes loops, so nothing
        // downstream needs its output except the renderers.
        ("fuse-fill-consume", fuse_fill_consume::transform),
        ("isolate-accumulate", isolate_accumulate::transform),
        // isolate-accumulate: single-use loop-private temps fold into a
        // self-referential tail (single-accumulate isolation for loop
        // candidacies). Runs after fuse (disjoint patterns); only
        // shrinks bodies, so order vs peers is irrelevant.
        // split-set: set[int] → small ∪ big partitions (runtime routing).
        // Speed-class — gated by SH2_SPLIT_SETS (set at -O3/-O4 by the
        // CLI, mirroring set_dual_loops).
        ("split-set", split_set::transform),
        // fbdev-frame: the node's own contract — `printf ... > /dev/fb0`
        // writes the FRAME, so the write becomes the device call that
        // consumes those bytes. Before the draw lift: a frame write is not
        // a command and must not be read as one.
        ("fbdev-frame", fbdev_frame::transform),
        // fbdev-hexrun: a call of a VERIFIED run-builder (the closed
        // doubling+remainder template) becomes `out = RepeatStr(unit, n)`,
        // the node whose law TextOps#repeat_str_sound already proves. The
        // C renderer dispatches it as one `_sh_repeat_v` fill instead of
        // ~65 grow-and-append stores. SH2_NO_GPU_ROWS=1 for the A/B gate.
        ("fbdev-hexrun", fbdev_hexrun::transform),
        // split-in-place: liveness-proven destructive buffer reuse for
        // `for w in $var` iteration — the source var's OWN buffer is
        // tokenized in place (delimiters stamped with NUL) instead of
        // copied into a scratch first. The rewrite is gated to the C
        // TARGET (transform_applies): only the C renderer consumes
        // Ext(Split{in_place}) (its for-in-split arm), and the embed/Carp
        // test pins fragment output with the target unset — where this
        // transform now skips. (Was PENDING here pending exactly that
        // gate; the census in split_inplace was hardened for activation:
        // full read+write coverage, eval/unknown refusal.)
        ("split-in-place", crate::shir_passes::split_inplace::transform),
        // method-lowerings: backend-neutral method calls a frontend emits
        // as MethodCall nodes — `abs` on an int receiver and `reverse` on
        // an array receiver. The A1 ingress runs it for every frontend;
        // the shell pipeline never emits these nodes, so it is a no-op
        // there. `unwrap_or_default` stays in the frontend (its default
        // depends on the frontend's type inference).
        ("method-lowerings", method_lowerings::transform),
    ]
}

/// Names to enable, from `SH2_TRANSFORMS` (comma-separated). `None` (unset
/// or blank) = ALL registered transforms; `Some(list)` = exactly those
/// names, plus any prerequisite a selected live pass declares (see
/// `with_prerequisites`). A retired spelling is dropped, so a list
/// containing only retired names enables NOTHING rather than falling back
/// to ALL; the drivers print the diagnostic (see
/// `retired_selection_diagnostics`).
fn enabled_names() -> Option<Vec<String>> {
    let raw = std::env::var("SH2_TRANSFORMS").ok()?;
    let mut saw_token = false;
    let names: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| {
            let keep = !s.is_empty();
            saw_token |= keep;
            keep
        })
        .filter(|s| retired_name(s).is_none())
        .map(str::to_string)
        .collect();
    if saw_token { Some(with_prerequisites(names)) } else { None }
}

/// A live pass may consume IR shape an earlier pass produces. Selecting it
/// by name must still run it, not silently decline for want of a pass the
/// user never named. `fbdev-hexrun` verifies the run-builder's FINAL shape:
/// `interp-fold` produces the `Interpolate` node for `${acc}${part}`, and
/// `counted-while-forinit` folds each `i=0; while …; i=$((i+1))` loop into
/// a `ForInit`, so the verified body is 10 statements instead of 13.
fn with_prerequisites(mut names: Vec<String>) -> Vec<String> {
    if names.iter().any(|n| n == "fbdev-hexrun") && transform_applies("fbdev-hexrun") {
        for dep in ["interp-fold", "counted-while-forinit"] {
            if !names.iter().any(|n| n == dep) {
                names.push(dep.to_string());
            }
        }
    }
    names
}

/// Apply the enabled transforms to the statement list. Returns true if any
/// changed. Called by `ast_to_ir` after `optimize_stmts` (NOT by
/// `ast_to_ir_raw` — raw = unoptimized).
pub fn apply(stmts: &mut Vec<IrStmt>) -> bool {
    // A previous compilation's per-function end-live map must never leak
    // into a transform-phase walk (test_lowering's): transform phase runs
    // pre-emission, before shir_to_estree sets it fresh. Unset = all-live.
    crate::shir::clear_fn_end_live();
    let enabled = enabled_names();
    let mut changed = false;
    // Per-transform timing (SH2_TIMING=1). Diagnostic only: it changes no
    // output and never short-circuits a pass.
    let timing = std::env::var_os("SH2_TIMING").is_some();
    let mut timings: Vec<(&'static str, f64)> = Vec::new();
    for (name, tf) in all() {
        if enabled.as_ref().map_or(true, |e| e.iter().any(|n| n == name))
            && transform_applies(name)
        {
            if timing {
                let t = std::time::Instant::now();
                changed |= tf(stmts);
                timings.push((name, t.elapsed().as_secs_f64()));
            } else {
                changed |= tf(stmts);
            }
        }
    }
    if timing {
        timings.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let total: f64 = timings.iter().map(|(_, s)| *s).sum();
        eprintln!("sh2: timing: transforms total {total:.3}s over {} passes", timings.len());
        for (name, s) in timings.iter().filter(|(_, s)| *s >= 0.002) {
            eprintln!("sh2: timing:   transform {name} {s:.3}s");
        }
    }
    // A `/dev/fb0` write no transform lowered is REFUSED by the backend
    // that would have to compile it — see `unlifted_write_refusal`. The C
    // backend emits its own `#error` in the generated program
    // (`c_backend::shir_to_c`); every other code target returns the refusal
    // as its compile error. Printing here would let a compile continue with
    // a device write it cannot honour.
    changed
}

/// The compile-time refusal for a `/dev/fb0` write no transform lowered.
///
/// `None` = every device write was lowered. Otherwise one sentence per
/// unlifted write, each naming the construct, the destination, and the
/// target that has no device primitive for it (a rendered target would
/// otherwise `open("/dev/fb0")` or shell out a redirect that fails only at
/// run time). The C backend keeps its `#error` inside the generated program;
/// every other code target returns this as the compile error.
pub fn unlifted_write_refusal(
    stmts: &[IrStmt],
    stmt_lines: &[(usize, usize)],
    target: &str,
    source: Option<&str>,
) -> Option<String> {
    let writes = fbdev_frame::unlifted_writes(stmts, stmt_lines, source);
    if writes.is_empty() {
        return None;
    }
    Some(
        writes
            .into_iter()
            .map(|w| format!("UNLIFTED WRITE (target {target}): {w}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Clear every transform's cached VERDICT state.
///
/// The analysis-only transforms compute a verdict into a `static Mutex`
/// and return `false` from `run()`; a RENDERER reads the verdict. That is
/// safe per compile (each recomputes its slot), but an out-of-band caller
/// that runs transforms in isolation — the `transform_laws` property test,
/// the bisect's `first-n` replay — must reset them, or run 2 observes run
/// 1's verdict and a determinism law is vacuously true.
pub fn reset_verdicts() {
    div_mod_pow2::clear_verdicts();
    i32_provable::clear_verdicts();
    sync_ok_loops::clear_verdicts();
    function_purity::clear_verdicts();
    hud_threadable::clear_verdicts();
    escape_classes::clear_verdicts();
    background_decide::clear_verdicts();
    string_accumulator::clear_verdicts();
    f32_narrow::clear_verdicts();
}


/// Is a named transform enabled under the `SH2_TRANSFORMS` gate
/// (empty/unset = ALL)? The renderer hooks that READ a transform's
/// verdict statics must consult the same gate, so the bisect machinery
/// (env-gated, no rebuild) can disable a transform end-to-end — including
/// the verdict computation a hook would otherwise re-run under the
/// compile lock (see shir.rs `shir_to_estree`: `sync-ok-loops`).
pub fn transform_enabled(name: &str) -> bool {
    if retired_name(name).is_some() {
        return false;
    }
    match enabled_names() {
        None => true,
        Some(v) => v.iter().any(|e| e == name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fbdev-gpu-hexrun` claimed the retired GPU/verb channel; the pass is
    /// `fbdev-hexrun`, and the old spelling is refused (it never silently
    /// selects the replacement).
    #[test]
    fn the_retired_hexrun_name_is_refused() {
        assert_eq!(retired_name("fbdev-gpu-hexrun"), Some("fbdev-hexrun"));
        assert_eq!(retired_name("fbdev-hexrun"), None);
        set_target(Some("c"));
        assert!(!transform_applies("fbdev-gpu-hexrun"));
        assert!(transform_applies("fbdev-hexrun"));
        set_target(None);
    }

    /// Selecting `fbdev-hexrun` alone must run it: the pass needs
    /// `interp-fold` + `counted-while-forinit` to reach the body shape its
    /// verifier accepts, and the selection declares them rather than
    /// silently declining. An unrelated pass gets no extra names.
    #[test]
    fn hexrun_declares_its_prerequisite_passes() {
        set_target(Some("c"));
        let got = with_prerequisites(vec!["fbdev-hexrun".to_string()]);
        assert!(got.iter().any(|n| n == "interp-fold"));
        assert!(got.iter().any(|n| n == "counted-while-forinit"));
        let unrelated = with_prerequisites(vec!["fbdev-frame".to_string()]);
        assert!(!unrelated.iter().any(|n| n == "interp-fold"));
        set_target(None);
    }

    #[test]
    fn target_defaults_to_none() {
        set_target(None);
        assert_eq!(target(), None);
        // Default: every transform applies to every backend.
        assert!(transform_applies("text-ops"));
        assert!(transform_applies("dead-store-elim"));
    }

    #[test]
    fn set_target_roundtrips() {
        set_target(Some("c"));
        assert_eq!(target().as_deref(), Some("c"));
        set_target(None);
        assert_eq!(target(), None);
    }

    #[test]
    fn backend_specific_transform_is_filtered() {
        // A transform that declares a target set is filtered when the
        // current target is outside it. (The example arm is commented out
        // in transform_applies; this test pins the mechanism shape.)
        set_target(Some("perl"));
        // With no restricted transforms registered, everything applies.
        assert!(transform_applies("text-ops"));
        set_target(None);
    }

    #[test]
    fn split_in_place_gated_to_c_only() {
        // Registered, but only for the C target: the flag's sole consumer
        // is the C for-in-split arm, and the embed/Carp test pins
        // fragment output with the target unset (where it must skip).
        set_target(Some("c"));
        assert!(transform_applies("split-in-place"));
        set_target(Some("perl"));
        assert!(!transform_applies("split-in-place"));
        set_target(Some("estree"));
        assert!(!transform_applies("split-in-place"));
        set_target(None);
        assert!(!transform_applies("split-in-place"));
    }

    #[test]
    fn str_chop_cursor_gated_to_c_only() {
        // The FieldGrab/FieldStrip render arms exist only in c_backend;
        // every other backend accepts the offer by extending this gate.
        set_target(Some("c"));
        assert!(transform_applies("str-chop-cursor"));
        set_target(Some("perl"));
        assert!(!transform_applies("str-chop-cursor"));
        set_target(Some("estree"));
        assert!(!transform_applies("str-chop-cursor"));
        set_target(None);
        assert!(!transform_applies("str-chop-cursor"));
    }

    #[test]
    fn str_splice_fold_gated_to_c_only() {
        // The StrSplice value + capacity-guarded store arms exist only in
        // c_backend; the unset target is the byte-pinned embed/A1-export
        // path and must skip (str-chop-cursor precedent).
        set_target(Some("c"));
        assert!(transform_applies("str-splice-fold"));
        set_target(Some("perl"));
        assert!(!transform_applies("str-splice-fold"));
        set_target(Some("estree"));
        assert!(!transform_applies("str-splice-fold"));
        set_target(None);
        assert!(!transform_applies("str-splice-fold"));
    }
}
