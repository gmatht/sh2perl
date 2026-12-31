// REAL-CODE PROOF of `src/shir_passes/run_spec.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real pure
// predicates carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// PROVED (for every input):
//   * `is_rewritten_word(s)` is true exactly for the shell-rewritten marker
//     word (`\x01SH2GLOB\x01` substring) or a leading `~`.
//   * `literal_words(argv)` is `Some(v)` exactly when every word is a plain
//     non-rewritten `Str`, with `v` the word texts; a non-literal or rewritten
//     word is refused (`None`).
//   * `RunSpec::head` returns the literal head text exactly for a leading
//     `Str`); `RunSpec::literal` is `literal_words`; `RunSpec::is_capture`
//     is exactly the four documented guards (no stdout target, no empty argv
//     word, no stderr FILE beside a herestring/heredoc payload).
//   * `execable_builtin` is exactly the program-equivalence table: `true`/
//     `false`/`pwd` only bare; `echo` only with no option-like or
//     backslash-bearing word after the head; every other name refused.
//   * the documented shape specs: a pipeline stage (`func == "pipeline"`),
//     a compound/`;`/`&&` body (more than one statement), a `2>`/`2>>` file
//     redirect, a refused descriptor dup (`2>&3`, `>&2`), the `2>&1` merge,
//     a herestring redirect, and a bash-builtin head (`readarray`) refused
//     unless execable and program-equivalent.
//   * Fidelity pins cover the accepted/refused rewrite markers, literal and
//     non-literal argv words, builtin table edges, capture guards, and the
//     redirect/compound/builtin-head shapes above.
//
// NOT COVERED HERE (kept out of the gate unless added below):
//   * `run_spec_parts_impl` (the recursive redirect/unwrap loop) and the
//     `heredoc_payload` loop are `external_body` under Verus and have no
//     `verus_spec` contract in this file; `heredoc_param`/`heredoc_payload`
//     are also `external_body`. Their pure shape rules are modelled by the
//     `spec_top_shape_ok`, `spec_redirect_safe` and `spec_builtin_head_ok`
//     predicates above. The abstract M6c shape laws stay in
//     `proofs/verus/run_spec.rs`.
//
// SOURCE EDITS (semantics-preserving):
//   * std string operations (`contains`, `starts_with('~')`, `starts_with('&')`,
//     `starts_with('-')`, `contains('\\')`, string equality) are wrapped by
//     `str_eq` and friends with contracts; `is_rewritten_word`,
//     `literal_words`, `RunSpec::head`, `RunSpec::is_capture`,
//     `execable_builtin` and `execable_echo_argv` use explicit index loops.
//   * `execable_echo_argv` uses an explicit `if ... { Some } else { None }`
//     in place of `bool::then_some`.
//   * `run_spec_parts_impl` uses explicit index loops for collecting nested
//     redirects and words, and if/else mode dispatch instead of `matches!`
//     on `&str`; `run_spec_parts_impl` is marked `external_body` only under
//     `verus_only` so the recursive call does not need a Verus decreases
//     clause. Behavior is unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * the string wrappers above (`has_glob_marker`, `starts_tilde`, `str_eq`,
//     `str_starts_amp`, `str_starts_dash`, `str_contains_bs`): std str
//     behaviour is assumed via the `spec_*` characters/substring specs;
//   * `crate::transforms::type_query::is_bash_builtin` is stubbed with the
//     61-entry table as `spec_bash_builtin`;
//   * `heredoc_param`/`heredoc_payload` and `run_spec_parts_impl` are
//     `external_body` under `verus_only`;
//   * the stub `ir` module's `Clone` impls are `external_body`;
//   * vstd specs for String/str/Vec/char primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/run_spec_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod transforms {
    pub mod type_query {
        #[cfg(verus_only)]
        use vstd::prelude::*;
        #[cfg(verus_only)]
        use vstd::string::*;
        verus! {
            #[verifier::external_body]
            pub fn is_bash_builtin(name: &str) -> (r: bool)
                ensures r == crate::spec_bash_builtin(name@),
            {
                unimplemented!()
            }
        }
    }
}

pub mod ir {
    #[cfg(verus_only)]
    use vstd::prelude::*;
    verus! {
        pub enum StrStyle {
            SingleQuoted,
            DoubleQuoted,
        }

        pub enum InterpPart {
            Lit(String),
            Expr(Box<IrExpr>),
        }

        pub struct IrRedirect {
            pub fd: Option<i32>,
            pub mode: String,
            pub target: IrExpr,
            pub interpolate: bool,
        }

        pub enum IrExpr {
            Str(String, StrStyle),
            Call { func: String, args: Vec<IrExpr> },
            Arrow(Vec<IrStmt>),
            Array(Vec<IrExpr>),
            Interpolate(Vec<InterpPart>),
        }

        pub enum IrStmt {
            Expr(IrExpr),
            Redirect {
                inner: Vec<IrStmt>,
                redirects: Vec<IrRedirect>,
            },
        }

        impl Clone for StrStyle {
            #[verifier::external_body]
            fn clone(&self) -> Self { unimplemented!() }
        }
        impl Clone for InterpPart {
            #[verifier::external_body]
            fn clone(&self) -> Self { unimplemented!() }
        }
        impl Clone for IrRedirect {
            #[verifier::external_body]
            fn clone(&self) -> Self { unimplemented!() }
        }
        impl Clone for IrExpr {
            #[verifier::external_body]
            fn clone(&self) -> Self { unimplemented!() }
        }
        impl Clone for IrStmt {
            #[verifier::external_body]
            fn clone(&self) -> Self { unimplemented!() }
        }
    }
}

verus! {

// ---- string tables -------------------------------------------------------

pub open spec fn spec_glob_marker() -> Seq<char> {
    seq!['\u{1}', 'S', 'H', '2', 'G', 'L', 'O', 'B', '\u{1}']
}

pub open spec fn spec_prefix_at(s: Seq<char>, i: int, p: Seq<char>) -> bool
    decreases p.len(),
{
    if p.len() == 0 {
        true
    } else if i >= s.len() {
        false
    } else {
        s[i] == p[0] && spec_prefix_at(s, i + 1, p.drop_first())
    }
}

pub open spec fn spec_has_glob_marker_from(s: Seq<char>, i: int) -> bool
    decreases s.len() - i,
{
    if i + spec_glob_marker().len() > s.len() {
        false
    } else if spec_prefix_at(s, i, spec_glob_marker()) {
        true
    } else {
        spec_has_glob_marker_from(s, i + 1)
    }
}

pub open spec fn spec_has_glob_marker(s: Seq<char>) -> bool {
    spec_has_glob_marker_from(s, 0)
}

pub open spec fn spec_str_starts_tilde(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '~'
}

pub open spec fn spec_str_starts_amp(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '&'
}

pub open spec fn spec_str_starts_dash(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '-'
}

pub open spec fn spec_contains_bs_from(s: Seq<char>, i: int) -> bool
    decreases s.len() - i,
{
    if i >= s.len() {
        false
    } else {
        s[i] == '\\' || spec_contains_bs_from(s, i + 1)
    }
}

pub open spec fn spec_str_contains_bs(s: Seq<char>) -> bool {
    spec_contains_bs_from(s, 0)
}

pub open spec fn spec_is_rewritten_word(s: Seq<char>) -> bool {
    spec_has_glob_marker(s) || spec_str_starts_tilde(s)
}

// ---- IR views ------------------------------------------------------------

pub open spec fn spec_word_is_plain(w: crate::ir::IrExpr) -> bool {
    match w {
        crate::ir::IrExpr::Str(s, _) => !spec_is_rewritten_word(s@),
        _ => false,
    }
}

pub open spec fn spec_word_text(w: crate::ir::IrExpr) -> Seq<char> {
    match w {
        crate::ir::IrExpr::Str(s, _) => s@,
        _ => Seq::empty(),
    }
}

pub open spec fn spec_word_empty(w: crate::ir::IrExpr) -> bool {
    match w {
        crate::ir::IrExpr::Str(s, _) => s@.len() == 0,
        _ => false,
    }
}

pub open spec fn spec_word_tail_ok(w: crate::ir::IrExpr) -> bool {
    match w {
        crate::ir::IrExpr::Str(s, _) => !spec_str_starts_tilde(s@),
        _ => true,
    }
}

pub open spec fn spec_target_starts_amp(t: crate::ir::IrExpr) -> bool {
    match t {
        crate::ir::IrExpr::Str(s, _) => spec_str_starts_amp(s@),
        _ => false,
    }
}

pub open spec fn spec_target_is_amp1(t: crate::ir::IrExpr) -> bool {
    match t {
        crate::ir::IrExpr::Str(s, _) => s@ == "&1"@,
        _ => false,
    }
}

pub open spec fn spec_target_bad_input(t: crate::ir::IrExpr) -> bool {
    match t {
        crate::ir::IrExpr::Str(s, _) => {
            spec_str_starts_amp(s@) || spec_is_rewritten_word(s@)
        }
        _ => false,
    }
}

pub open spec fn spec_literal_words_match(
    argv: Seq<crate::ir::IrExpr>,
    r: Option<Vec<String>>,
) -> bool {
    match r {
        None => exists|j: int| 0 <= j < argv.len() && !spec_word_is_plain(argv[j]),
        Some(v) => {
            v@.len() == argv.len()
                && (forall|j: int| 0 <= j < argv.len()
                    ==> spec_word_is_plain(argv[j])
                        && v@[j]@ == spec_word_text(argv[j]))
        }
    }
}

pub open spec fn spec_head(argv: Seq<crate::ir::IrExpr>) -> Option<Seq<char>> {
    if argv.len() == 0 {
        None
    } else {
        match argv[0] {
            crate::ir::IrExpr::Str(s, _) => Some(s@),
            _ => None,
        }
    }
}

pub open spec fn spec_argv_has_empty_prefix(argv: Seq<crate::ir::IrExpr>, i: int) -> bool
    decreases i,
{
    if i <= 0 || i > argv.len() {
        false
    } else {
        spec_argv_has_empty_prefix(argv, i - 1) || spec_word_empty(argv[i - 1])
    }
}

pub open spec fn spec_argv_has_empty(argv: Seq<crate::ir::IrExpr>) -> bool {
    spec_argv_has_empty_prefix(argv, argv.len() as int)
}

pub open spec fn spec_is_capture(
    stdout: Option<real::StdoutTarget>,
    argv: Seq<crate::ir::IrExpr>,
    stderr: Option<real::StderrTarget>,
    stdin: Option<real::StdinPayload>,
) -> bool {
    stdout is None
        && !spec_argv_has_empty(argv)
        && !((match stderr { Some(real::StderrTarget::File(_)) => true, _ => false })
            && (match stdin {
                Some(real::StdinPayload::HereString(_)) | Some(real::StdinPayload::Heredoc(_)) => true,
                _ => false,
            }))
}

pub open spec fn spec_views_strings(v: Seq<String>) -> Seq<Seq<char>> {
    Seq::<Seq<char>>::new(v.len(), |i: int| v[i]@)
}

pub open spec fn spec_execable_builtin(argv: Seq<Seq<char>>) -> bool {
    if argv.len() == 0 {
        false
    } else if argv[0] == "true"@ || argv[0] == "false"@ {
        argv.len() == 1
    } else if argv[0] == "pwd"@ {
        argv.len() == 1
    } else if argv[0] == "echo"@ {
        forall|j: int| 1 <= j < argv.len()
            ==> !spec_str_starts_dash(argv[j]) && !spec_str_contains_bs(argv[j])
    } else {
        false
    }
}

pub open spec fn spec_bash_builtin(name: Seq<char>) -> bool {
    name == "."@ || name == ":"@ || name == "["@ || name == "alias"@
    || name == "bg"@ || name == "bind"@ || name == "break"@ || name == "builtin"@
    || name == "caller"@ || name == "cd"@ || name == "command"@ || name == "compgen"@
    || name == "complete"@ || name == "compopt"@ || name == "continue"@
    || name == "declare"@ || name == "dirs"@ || name == "disown"@ || name == "echo"@
    || name == "enable"@ || name == "eval"@ || name == "exec"@ || name == "exit"@
    || name == "export"@ || name == "false"@ || name == "fc"@ || name == "fg"@
    || name == "getopts"@ || name == "hash"@ || name == "help"@ || name == "history"@
    || name == "jobs"@ || name == "kill"@ || name == "let"@ || name == "local"@
    || name == "logout"@ || name == "mapfile"@ || name == "popd"@ || name == "printf"@
    || name == "pushd"@ || name == "pwd"@ || name == "read"@ || name == "readarray"@
    || name == "readonly"@ || name == "return"@ || name == "set"@ || name == "shift"@
    || name == "shopt"@ || name == "source"@ || name == "suspend"@ || name == "test"@
    || name == "times"@ || name == "trap"@ || name == "true"@ || name == "type"@
    || name == "typeset"@ || name == "ulimit"@ || name == "umask"@ || name == "unalias"@
    || name == "unset"@ || name == "wait"@
}


// ---- top-level run-spec shape predicates (documented accepted/refused) ---

pub open spec fn spec_call_head_allowed(func: Seq<char>) -> bool {
    func == "exec"@ || func == "builtin"@
}

pub open spec fn spec_top_shape_ok(stmts: Seq<crate::ir::IrStmt>) -> bool {
    if stmts.len() != 1 {
        false
    } else {
        match stmts[0] {
            crate::ir::IrStmt::Expr(crate::ir::IrExpr::Call { func, .. }) => spec_call_head_allowed(func@),
            crate::ir::IrStmt::Redirect { .. } => true,
            _ => false,
        }
    }
}

pub open spec fn spec_eff_fd(r: crate::ir::IrRedirect) -> int {
    if r.mode@ == "r"@ || r.mode@ == "herestring"@ || r.mode@ == "heredoc"@ {
        match r.fd { Some(x) => x as int, None => 0 }
    } else {
        match r.fd { Some(x) => x as int, None => 1 }
    }
}

pub open spec fn spec_redirect_safe(r: crate::ir::IrRedirect) -> bool {
    let fd = spec_eff_fd(r);
    let m = r.mode@;
    if fd == 0 && m == "herestring"@ {
        true
    } else if fd == 0 && m == "heredoc"@ {
        true
    } else if fd == 0 && m == "r"@ {
        !spec_target_bad_input(r.target)
    } else if fd == 2 && (m == "w"@ || m == "a"@) && !spec_target_starts_amp(r.target) {
        true
    } else if fd == 2 && m == "w"@ && spec_target_is_amp1(r.target) {
        true
    } else if fd == 1 && (m == "w"@ || m == "a"@) && !spec_target_starts_amp(r.target) {
        true
    } else {
        false
    }
}

pub open spec fn spec_builtin_head_ok(
    cmd: Seq<char>,
    argv: Seq<Seq<char>>,
    execable: bool,
) -> bool {
    !spec_bash_builtin(cmd) || (execable && spec_execable_builtin(argv))
}

proof fn pin_compound_body_refused(stmts: Seq<crate::ir::IrStmt>)
    requires stmts.len() != 1
    ensures !spec_top_shape_ok(stmts)
{
}

proof fn pin_pipeline_stage_head_refused(func: Seq<char>)
    requires func == "pipeline"@
    ensures !spec_call_head_allowed(func)
{
}

proof fn pin_herestring_redirect_safe(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 0,
        r.mode@ == "herestring"@,
    ensures spec_redirect_safe(r)
{
}

proof fn pin_stderr_file_redirect_safe(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 2,
        r.mode@ == "w"@,
        !spec_target_starts_amp(r.target),
    ensures spec_redirect_safe(r)
{
}

proof fn pin_stderr_append_redirect_safe(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 2,
        r.mode@ == "a"@,
        !spec_target_starts_amp(r.target),
    ensures spec_redirect_safe(r)
{
}

proof fn pin_stderr_dup_other_refused(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 2,
        r.mode@ == "w"@,
        spec_target_starts_amp(r.target),
        !spec_target_is_amp1(r.target),
    ensures !spec_redirect_safe(r)
{
}

proof fn pin_stdout_dup_refused(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 1,
        r.mode@ == "w"@ || r.mode@ == "a"@,
        spec_target_starts_amp(r.target),
    ensures !spec_redirect_safe(r)
{
}

proof fn pin_2_to_1_merge_safe(r: crate::ir::IrRedirect)
    requires
        spec_eff_fd(r) == 2,
        r.mode@ == "w"@,
        spec_target_is_amp1(r.target),
    ensures spec_redirect_safe(r)
{
}

proof fn pin_builtin_head_refused_without_exec(
    cmd: Seq<char>,
    argv: Seq<Seq<char>>,
)
    requires spec_bash_builtin(cmd)
    ensures !spec_builtin_head_ok(cmd, argv, false)
{
}

proof fn pin_readarray_builtin_head_refused()
    ensures
        spec_bash_builtin("readarray"@),
        !spec_execable_builtin(seq!["readarray"@]),
        !spec_builtin_head_ok("readarray"@, seq!["readarray"@], true),
        !spec_builtin_head_ok("readarray"@, seq!["readarray"@], false),
{
}

proof fn pin_external_exec_head_ok(
    cmd: Seq<char>,
    argv: Seq<Seq<char>>,
)
    requires !spec_bash_builtin(cmd)
    ensures spec_builtin_head_ok(cmd, argv, false)
{
}

// ---- proof helpers -------------------------------------------------------

proof fn lemma_views_strings_self(v: Seq<String>)
    ensures
        v.len() == spec_views_strings(v).len(),
        forall|j: int| 0 <= j < v.len() ==> v[j]@ == spec_views_strings(v)[j],
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_views_strings_self(v.drop_first());
        assert(spec_views_strings(v).len() == v.len());
        assert forall|j: int| 0 <= j < v.len() implies v[j]@ == spec_views_strings(v)[j] by {
            assert(spec_views_strings(v)[j] == v[j]@);
        };
    }
}

proof fn lemma_views_strings_index(v: Seq<String>, j: int)
    requires 0 <= j < v.len()
    ensures
        spec_views_strings(v)[j] == v[j]@,
        spec_views_strings(v).len() == v.len(),
{
    assert(spec_views_strings(v)[j] == v[j]@);
    assert(spec_views_strings(v).len() == v.len());
}

// ---- fidelity pins (symbolic shapes of the accepted/refused rules) -------

proof fn pin_marker_word_is_rewritten(s: Seq<char>)
    requires spec_has_glob_marker(s)
    ensures spec_is_rewritten_word(s)
{
}

proof fn pin_tilde_word_is_rewritten(s: Seq<char>)
    requires spec_str_starts_tilde(s)
    ensures spec_is_rewritten_word(s)
{
}

proof fn pin_plain_word_not_rewritten(w: crate::ir::IrExpr)
    requires spec_word_is_plain(w)
    ensures !spec_is_rewritten_word(spec_word_text(w))
{
    match w {
        crate::ir::IrExpr::Str(s, _) => {
            assert(spec_word_text(w) == s@);
        }
        _ => {}
    }
}

proof fn pin_literal_words_refuse_nonliteral(argv: Seq<crate::ir::IrExpr>, j: int)
    requires
        0 <= j < argv.len(),
        !spec_word_is_plain(argv[j]),
    ensures
        spec_literal_words_match(argv, None),
{
    assert(exists|k: int| 0 <= k < argv.len() && !spec_word_is_plain(argv[k]));
}

proof fn pin_head_only_literal(argv: Seq<crate::ir::IrExpr>)
    requires
        argv.len() > 0,
        spec_word_is_plain(argv[0]),
    ensures
        spec_head(argv) == Some(spec_word_text(argv[0])),
{
    match argv[0] {
        crate::ir::IrExpr::Str(s, _) => {}
        _ => {}
    }
}

proof fn pin_capture_refuses_stdout(
    stdout: Option<real::StdoutTarget>,
    argv: Seq<crate::ir::IrExpr>,
    stderr: Option<real::StderrTarget>,
    stdin: Option<real::StdinPayload>,
)
    requires match stdout { Some(_) => true, _ => false }
    ensures !spec_is_capture(stdout, argv, stderr, stdin)
{
}

proof fn pin_capture_refuses_stderr_with_herestring(
    stdout: Option<real::StdoutTarget>,
    argv: Seq<crate::ir::IrExpr>,
    stderr: Option<real::StderrTarget>,
    stdin: Option<real::StdinPayload>,
)
    requires
        match stderr { Some(real::StderrTarget::File(_)) => true, _ => false },
        match stdin {
            Some(real::StdinPayload::HereString(_)) | Some(real::StdinPayload::Heredoc(_)) => true,
            _ => false,
        },
    ensures !spec_is_capture(stdout, argv, stderr, stdin)
{
}

proof fn pin_external_execable_is_false(argv: Seq<Seq<char>>)
    requires
        argv.len() > 0,
        argv[0] != "true"@ && argv[0] != "false"@ && argv[0] != "pwd"@ && argv[0] != "echo"@,
    ensures !spec_execable_builtin(argv)
{
}

proof fn pin_true_only_bare(argv: Seq<Seq<char>>)
    requires argv.len() > 0 && argv[0] == "true"@ && argv.len() > 1
    ensures !spec_execable_builtin(argv)
{
}

proof fn pin_echo_option_refused(argv: Seq<Seq<char>>, j: int)
    requires
        argv.len() > 0 && argv[0] == "echo"@,
        1 <= j < argv.len(),
        spec_str_starts_dash(argv[j]),
    ensures !spec_execable_builtin(argv)
{
    assert(exists|k: int| 1 <= k < argv.len()
        && (spec_str_starts_dash(argv[k]) || spec_str_contains_bs(argv[k])));
}

proof fn pin_echo_backslash_refused(argv: Seq<Seq<char>>, j: int)
    requires
        argv.len() > 0 && argv[0] == "echo"@,
        1 <= j < argv.len(),
        spec_str_contains_bs(argv[j]),
    ensures !spec_execable_builtin(argv)
{
    assert(exists|k: int| 1 <= k < argv.len()
        && (spec_str_starts_dash(argv[k]) || spec_str_contains_bs(argv[k])));
}

proof fn pin_builtin_head_readarray_is_builtin()
    ensures spec_bash_builtin("readarray"@)
{
}

proof fn pin_true_is_builtin_and_execable()
    ensures
        spec_bash_builtin("true"@),
        spec_execable_builtin(seq!["true"@]),
{
}

#[path = "../../src/shir_passes/run_spec.rs"]
mod real;

} // verus!

fn main() {}
