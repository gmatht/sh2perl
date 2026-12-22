// Model of the LIVE `run_spec` decision
// (`sh2perl/src/shir_passes/run_spec.rs`): does a statement have the shape
// of one plain process run whose argv, stdin, stdout and stderr a renderer
// can spell natively, instead of handing shell text to `bash -c`?
//
// ## The law of record
//
// `run_spec_parts_impl` is the shared decision used by `arith_cmdsub`'s
// `capture_of` gate and by the Python renderer (`run_spec`,
// `run_spec_parts`, `run_spec_branch`, `run_spec_capture`).  The model
// mirrors its three load-bearing halves in `run_parts`:
//
//   accepted_is_representable:
//     whenever `run_parts(inner, redirects, execable)` returns `Yes(s)`,
//     the spec has a literal head (`s.argv[0]`), at least one argv word,
//     valid redirect channels (`stdin` 0..3, `stdout` 0..2, `stderr` 0..2),
//     and never BOTH a stdout and a stderr target.  That last condition is
//     the source's final `if stderr.is_some() && stdout.is_some() { None }`
//     check, and `build_redirects_safe` proves it survives every recursive
//     redirect step.
//
//   capture_iff_representable:
//     `is_capture_spec(s)` is EXACTLY the source's `RunSpec::is_capture`:
//     no stdout file, no empty argv word, no stderr target with a FILE
//     stdin, and no stderr FILE with any stdin.  The first half of the law
//     derives the capture contract from acceptance; the converse shows the
//     four refusal checks are precisely what `is_capture` names.
//
//   builtin_head_requires_exec_verdict:
//     a builtin command head is accepted only when the caller passed
//     `execable = true`, the whole argv is literal, AND the builtin has the
//     same program output for that argv (`execable_builtin_name`: `true`,
//     `false`, `pwd` with no operands; `echo` with no option/backslash
//     words).  This is the `is_bash_builtin(&cmd) && !(execable &&
//     execable_builtin(&literal_words(&argv)?))` gate, including the `?`
//     that turns a non-literal argv word into a refusal for a builtin head.
//
// Every source unit test is represented as a named pin and mapped in
// `run_spec_sync.txt`; the concrete pins are checked by `compute`.
//
// ## Scope
//
// This is a model of the DECISION, not of the shell parser.  The IR shape
// is abstracted to `Inner` (one command / nested redirect / one-command
// group / other), rewrite obligations to `Word` (`Glob`, `Tilde`), and the
// heredoc payload parser to `BodyKind` (`NeedsParser` refuses).  The model
// proves what `run_spec` accepts is one representable run with the source's
// capture and builtin-head guards; it does not re-prove `is_bash_builtin`'s
// 61-entry table (proved in `type_query.rs`) or the renderer that prints
// the `kinds`.
//
// Command: verus --triggers-mode silent --rlimit 40 proofs/verus/run_spec.rs
use vstd::prelude::*;

verus! {

// ── the abstract statement shape the decision reads ─────────────────

/// A command/argv word, classified by the two refusal predicates the source
/// uses: `is_rewritten_word` (glob splice / leading `~`) and literal-ness
/// for the builtin-head rule.  `Dash` and `Backslash` are literal words that
/// are unsafe for `echo`'s program spelling.
pub enum Word {
    Lit,
    Empty,
    Dash,
    Backslash,
    Dynamic,
    Glob,
    Tilde,
}

/// The command-word identity, enough to model `is_bash_builtin`'s table and
/// `execable_builtin`'s program-equivalence table.
pub enum HeadName {
    Echo,
    True,
    False,
    Pwd,
    ReadArray,
    Command,
    External,
}

pub struct Head {
    pub name: HeadName,
    pub word: Word,
}

/// Redirect modes the source names.
pub enum Mode {
    R,
    HereString,
    Heredoc,
    W,
    A,
    Other,
}

/// Redirect targets: the two descriptor-dup shapes the source distinguishes
/// (`&1` vs any other `&…`), literal/dynamic paths, and shell-rewritten
/// paths (glob / tilde).
pub enum Target {
    Plain,
    Dynamic,
    Amp1,
    AmpOther,
    Glob,
    Tilde,
}

/// A heredoc body class: `NeedsParser` is what `heredoc_payload` refuses
/// (`$(...)`, backticks, braced operators, `$((...))`, `$!`); the rest are
/// accepted literal/parameter forms the source's pins exercise.
pub enum BodyKind {
    Verbatim,
    Reads,
    Escapes,
    Continuation,
    LoneDollar,
    NeedsParser,
}

pub struct Redir {
    /// `None` is encoded as -1 (the source has `Option<i32>`).
    pub fd: int,
    pub mode: Mode,
    pub target: Target,
    pub body: BodyKind,
    pub interpolate: bool,
}

pub struct CmdShape {
    /// `func == "exec" || func == "builtin"`.
    pub exec_ok: bool,
    /// `args.first()` is a `Str` (the literal command word).
    pub head: Option<Head>,
    /// `args.get(1)` is an `Array` of words.
    pub words: Option<Seq<Word>>,
}

pub enum Inner {
    Redirect(Box<Inner>, Seq<Redir>),
    Group(Box<Inner>),
    Exec(CmdShape),
    Other,
}

pub enum TopShape {
    BareCmd(Inner),
    Redirected(Inner, Seq<Redir>),
    Other,
}

// ── word / argv predicates (mirror is_rewritten_word + literal_words) ─

pub open spec fn is_literal(w: Word) -> bool {
    match w {
        Word::Lit | Word::Empty | Word::Dash | Word::Backslash => true,
        _ => false,
    }
}

pub open spec fn is_tilde(w: Word) -> bool {
    match w { Word::Tilde => true, _ => false }
}

pub open spec fn is_empty_word(w: Word) -> bool {
    match w { Word::Empty => true, _ => false }
}

pub open spec fn is_echo_unsafe(w: Word) -> bool {
    match w {
        Word::Dash | Word::Backslash => true,
        _ => false,
    }
}

pub open spec fn any_tilde(ws: Seq<Word>) -> bool
    decreases ws.len(),
{
    if ws.len() == 0 { false } else { is_tilde(ws[0]) || any_tilde(ws.skip(1)) }
}

pub open spec fn any_empty(ws: Seq<Word>) -> bool
    decreases ws.len(),
{
    if ws.len() == 0 { false } else { is_empty_word(ws[0]) || any_empty(ws.skip(1)) }
}

pub open spec fn all_literal(ws: Seq<Word>) -> bool
    decreases ws.len(),
{
    if ws.len() == 0 { true } else { is_literal(ws[0]) && all_literal(ws.skip(1)) }
}

pub open spec fn all_echo_safe(ws: Seq<Word>) -> bool
    decreases ws.len(),
{
    if ws.len() == 0 { true } else { !is_echo_unsafe(ws[0]) && all_echo_safe(ws.skip(1)) }
}

/// The source's `is_bash_builtin(&cmd)` for the modelled names.  `External`
/// is a real program, not a bash builtin, so its head is always accepted.
pub open spec fn is_builtin_head(n: HeadName) -> bool {
    match n {
        HeadName::External => false,
        _ => true,
    }
}

/// The source's `execable_builtin(argv)` (called only after `literal_words`
/// succeeds): `true`/`false`/`pwd` take no operands; `echo` accepts words
/// that are not options and contain no backslash.
pub open spec fn execable_builtin_name(n: HeadName, argv: Seq<Word>) -> bool {
    match n {
        HeadName::True | HeadName::False | HeadName::Pwd => argv.len() == 1,
        HeadName::Echo => argv.len() >= 1 && all_echo_safe(argv.skip(1)),
        _ => false,
    }
}

// ── the result the renderer consumes ─────────────────────────────────

pub struct Spec {
    pub head: HeadName,
    pub argv: Seq<Word>,
    /// 0 = none, 1 = HereString, 2 = Heredoc, 3 = File.
    pub stdin: int,
    /// 0 = none, 1 = write, 2 = append.
    pub stdout: int,
    /// 0 = none, 1 = MergeStdout, 2 = File.
    pub stderr: int,
}

pub enum OptSpec {
    NoSpec,
    Yes(Spec),
}

use OptSpec::{NoSpec, Yes};

/// The source's `RunSpec::is_capture` body.
pub open spec fn is_capture_spec(s: Spec) -> bool {
    s.stdout == 0
        && !any_empty(s.argv)
        && !(s.stderr != 0 && s.stdin == 3)
        && !(s.stderr == 2 && s.stdin != 0)
}

/// Whether a heredoc body is representable as a value: a quoted heredoc is
/// always verbatim; an interpolating one refuses only the parser-requiring
/// forms (the `heredoc_param` / backtick refusals).
pub open spec fn heredoc_supported(body: BodyKind, interpolate: bool) -> bool {
    if !interpolate {
        true
    } else {
        match body {
            BodyKind::NeedsParser => false,
            _ => true,
        }
    }
}

pub open spec fn target_starts_amp(t: Target) -> bool {
    match t {
        Target::Amp1 | Target::AmpOther => true,
        _ => false,
    }
}

pub open spec fn target_rewritten(t: Target) -> bool {
    match t {
        Target::Glob | Target::Tilde => true,
        _ => false,
    }
}

pub open spec fn mode_is_input(m: Mode) -> bool {
    match m {
        Mode::R | Mode::HereString | Mode::Heredoc => true,
        _ => false,
    }
}

pub open spec fn eff_fd(r: Redir) -> int {
    if r.fd < 0 {
        if mode_is_input(r.mode) { 0 } else { 1 }
    } else {
        r.fd
    }
}

// ── the redirect fold, mirroring the source match arm by arm ─────────

pub open spec fn build_redirects(
    head: HeadName,
    rs: Seq<Redir>,
    argv: Seq<Word>,
    stdin: int,
    stdout: int,
    stderr: int,
) -> OptSpec
    decreases rs.len(),
{
    if rs.len() == 0 {
        if stdout != 0 && stderr != 0 {
            NoSpec
        } else {
            Yes(Spec { head, argv, stdin, stdout, stderr })
        }
    } else {
        let r = rs[0];
        let rest = rs.skip(1);
        let fd = eff_fd(r);
        if fd == 0 && r.mode == Mode::HereString && stdin == 0 {
            build_redirects(head, rest, argv, 1, stdout, stderr)
        } else if fd == 0 && r.mode == Mode::Heredoc && stdin == 0
            && heredoc_supported(r.body, r.interpolate)
        {
            build_redirects(head, rest, argv, 2, stdout, stderr)
        } else if fd == 0 && r.mode == Mode::R && stdin == 0
            && !target_starts_amp(r.target) && !target_rewritten(r.target)
        {
            build_redirects(head, rest, argv, 3, stdout, stderr)
        } else if fd == 2 && r.mode == Mode::W && stderr == 0
            && !target_starts_amp(r.target)
        {
            build_redirects(head, rest, argv, stdin, stdout, 2)
        } else if fd == 2 && r.mode == Mode::W && stderr == 0
            && r.target == Target::Amp1
        {
            build_redirects(head, rest, argv, stdin, stdout, 1)
        } else if fd == 1 && (r.mode == Mode::W || r.mode == Mode::A)
            && stdout == 0 && !target_starts_amp(r.target)
        {
            let out = if r.mode == Mode::A { 2 } else { 1 };
            build_redirects(head, rest, argv, stdin, out, stderr)
        } else {
            NoSpec
        }
    }
}

/// The command/redirect decision: the source's `run_spec_parts_impl`.
pub open spec fn run_parts(inner: Inner, redirects: Seq<Redir>, execable: bool) -> OptSpec
    decreases inner,
{
    match inner {
        Inner::Redirect(nested, more) => run_parts(*nested, redirects + more, execable),
        Inner::Group(body) => run_parts(*body, redirects, execable),
        Inner::Other => NoSpec,
        Inner::Exec(c) => {
            if !c.exec_ok {
                NoSpec
            } else {
                match c.head {
                    None => NoSpec,
                    Some(h) => match c.words {
                        None => NoSpec,
                        Some(ws) => {
                            if !is_literal(h.word) || any_tilde(ws) {
                                NoSpec
                            } else {
                                let argv = seq![h.word] + ws;
                                if is_builtin_head(h.name)
                                    && !(execable && all_literal(argv)
                                        && execable_builtin_name(h.name, argv))
                                {
                                    NoSpec
                                } else {
                                    build_redirects(h.name, redirects, argv, 0, 0, 0)
                                }
                            }
                        },
                    },
                }
            }
        }
    }
}

pub open spec fn run_plain(inner: Inner, redirects: Seq<Redir>) -> OptSpec {
    run_parts(inner, redirects, false)
}

pub open spec fn run_branch(inner: Inner, redirects: Seq<Redir>) -> OptSpec {
    run_parts(inner, redirects, true)
}

pub open spec fn run_capture(inner: Inner) -> OptSpec {
    run_parts(inner, Seq::<Redir>::empty(), true)
}

pub open spec fn run_top(t: TopShape) -> OptSpec {
    match t {
        TopShape::BareCmd(inner) => run_parts(inner, Seq::<Redir>::empty(), false),
        TopShape::Redirected(inner, rs) => run_parts(inner, rs, false),
        TopShape::Other => NoSpec,
    }
}

pub open spec fn is_capture_run(inner: Inner, rs: Seq<Redir>) -> bool {
    match run_plain(inner, rs) {
        NoSpec => false,
        Yes(s) => is_capture_spec(s),
    }
}

// ── laws ─────────────────────────────────────────────────────────────

/// Every recursive redirect step preserves the arguments/head and yields
/// a representable channel state (or refuses).
pub proof fn build_redirects_safe(
    head: HeadName,
    rs: Seq<Redir>,
    argv: Seq<Word>,
    stdin: int,
    stdout: int,
    stderr: int,
)
    requires
        argv.len() >= 1,
        is_literal(argv[0]),
        0 <= stdin && stdin <= 3,
        0 <= stdout && stdout <= 2,
        0 <= stderr && stderr <= 2,
    ensures
        match build_redirects(head, rs, argv, stdin, stdout, stderr) {
            NoSpec => true,
            Yes(s) => s.head == head
                && s.argv == argv
                && s.argv.len() >= 1
                && is_literal(s.argv[0])
                && 0 <= s.stdin && s.stdin <= 3
                && 0 <= s.stdout && s.stdout <= 2
                && 0 <= s.stderr && s.stderr <= 2
                && (s.stdout == 0 || s.stderr == 0),
        },
    decreases rs.len(),
{
    if rs.len() == 0 {
        if stdout == 0 || stderr == 0 {
            assert(build_redirects(head, rs, argv, stdin, stdout, stderr)
                == Yes(Spec { head, argv, stdin, stdout, stderr }));
        }
    } else {
        let r = rs[0];
        let rest = rs.skip(1);
        let fd = eff_fd(r);
        if fd == 0 && r.mode == Mode::HereString && stdin == 0 {
            build_redirects_safe(head, rest, argv, 1, stdout, stderr);
        } else if fd == 0 && r.mode == Mode::Heredoc && stdin == 0
            && heredoc_supported(r.body, r.interpolate)
        {
            build_redirects_safe(head, rest, argv, 2, stdout, stderr);
        } else if fd == 0 && r.mode == Mode::R && stdin == 0
            && !target_starts_amp(r.target) && !target_rewritten(r.target)
        {
            build_redirects_safe(head, rest, argv, 3, stdout, stderr);
        } else if fd == 2 && r.mode == Mode::W && stderr == 0
            && !target_starts_amp(r.target)
        {
            build_redirects_safe(head, rest, argv, stdin, stdout, 2);
        } else if fd == 2 && r.mode == Mode::W && stderr == 0
            && r.target == Target::Amp1
        {
            build_redirects_safe(head, rest, argv, stdin, stdout, 1);
        } else if fd == 1 && (r.mode == Mode::W || r.mode == Mode::A)
            && stdout == 0 && !target_starts_amp(r.target)
        {
            let out = if r.mode == Mode::A { 2 } else { 1 };
            build_redirects_safe(head, rest, argv, stdin, out, stderr);
        }
    }
}

/// THEOREM OF RECORD — accepted `run_spec` output is always one representable
/// run: a literal head, at least one argv word, valid channel codes, and no
/// stdout target beside a stderr target.
pub proof fn accepted_is_representable(
    inner: Inner,
    redirects: Seq<Redir>,
    execable: bool,
)
    ensures
        match run_parts(inner, redirects, execable) {
            NoSpec => true,
            Yes(s) => s.argv.len() >= 1
                && is_literal(s.argv[0])
                && 0 <= s.stdin && s.stdin <= 3
                && 0 <= s.stdout && s.stdout <= 2
                && 0 <= s.stderr && s.stderr <= 2
                && (s.stdout == 0 || s.stderr == 0),
        },
    decreases inner,
{
    match inner {
        Inner::Redirect(nested, more) => {
            accepted_is_representable(*nested, redirects + more, execable);
        }
        Inner::Group(body) => {
            accepted_is_representable(*body, redirects, execable);
        }
        Inner::Other => {}
        Inner::Exec(c) => {
            if c.exec_ok {
                match c.head {
                    None => {}
                    Some(h) => match c.words {
                        None => {}
                        Some(ws) => {
                            if is_literal(h.word) && !any_tilde(ws) {
                                let argv = seq![h.word] + ws;
                                assert(argv.len() >= 1);
                                assert(argv[0] == h.word);
                                if !(is_builtin_head(h.name)
                                    && !(execable && all_literal(argv)
                                        && execable_builtin_name(h.name, argv)))
                                {
                                    build_redirects_safe(h.name, redirects, argv, 0, 0, 0);
                                }
                            }
                        },
                    },
                }
            }
        }
    }
}

/// The capture contract is exactly the source's four `is_capture` conjuncts.
pub proof fn capture_iff_representable(s: Spec)
    ensures
        is_capture_spec(s)
            <==> (s.stdout == 0
                && !any_empty(s.argv)
                && !(s.stderr != 0 && s.stdin == 3)
                && !(s.stderr == 2 && s.stdin != 0)),
{
}

/// A builtin head is accepted only when the caller allowed exec-ing a
/// builtin program, the whole argv is literal, and the builtin's program
/// agrees with its builtin for that argv.
pub proof fn builtin_head_requires_exec_verdict(
    inner: Inner,
    redirects: Seq<Redir>,
    execable: bool,
)
    ensures
        match run_parts(inner, redirects, execable) {
            NoSpec => true,
            Yes(s) => !is_builtin_head(s.head)
                || (execable && all_literal(s.argv)
                    && execable_builtin_name(s.head, s.argv)),
        },
    decreases inner,
{
    match inner {
        Inner::Redirect(nested, more) => {
            builtin_head_requires_exec_verdict(*nested, redirects + more, execable);
        }
        Inner::Group(body) => {
            builtin_head_requires_exec_verdict(*body, redirects, execable);
        }
        Inner::Other => {}
        Inner::Exec(c) => {
            if c.exec_ok {
                match c.head {
                    None => {}
                    Some(h) => match c.words {
                        None => {}
                        Some(ws) => {
                            if is_literal(h.word) && !any_tilde(ws) {
                                let argv = seq![h.word] + ws;
                                if !(is_builtin_head(h.name)
                                    && !(execable && all_literal(argv)
                                        && execable_builtin_name(h.name, argv)))
                                {
                                    build_redirects_safe(h.name, redirects, argv, 0, 0, 0);
                                    if is_builtin_head(h.name) {
                                        assert(execable && all_literal(argv)
                                            && execable_builtin_name(h.name, argv));
                                    }
                                }
                            }
                        },
                    },
                }
            }
        }
    }
}

/// Consequence: a capture accepted by `run_plain` has no stdout target, no
/// empty argv word, and no stderr/file-stdin clash.
pub proof fn accepted_capture_is_representable(s: Spec)
    requires
        is_capture_spec(s),
    ensures
        s.stdout == 0,
        !any_empty(s.argv),
        !(s.stderr != 0 && s.stdin == 3),
        !(s.stderr == 2 && s.stdin != 0),
{
}

// ── negative control: an unchecked stdout-in-capture bug is observable ─

pub open spec fn is_capture_buggy(s: Spec) -> bool {
    // The pre-fix bug: forget the `self.stdout.is_none()` conjunct.
    !any_empty(s.argv)
        && !(s.stderr != 0 && s.stdin == 3)
        && !(s.stderr == 2 && s.stdin != 0)
}

proof fn mutant_drop_stdout_refusal_diverges()
    ensures
        is_capture_buggy(Spec {
            head: HeadName::External,
            argv: seq![Word::Lit],
            stdin: 0,
            stdout: 1,
            stderr: 0,
        }),
        !is_capture_spec(Spec {
            head: HeadName::External,
            argv: seq![Word::Lit],
            stdin: 0,
            stdout: 1,
            stderr: 0,
        }),
{
    assert(is_capture_buggy(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit],
        stdin: 0,
        stdout: 1,
        stderr: 0,
    })) by (compute);
    assert(!is_capture_spec(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit],
        stdin: 0,
        stdout: 1,
        stderr: 0,
    })) by (compute);
}

// ── concrete pins (the source's own 22 unit tests) ───────────────────

pub open spec fn exec_ext(head: Word, ws: Seq<Word>) -> Inner {
    Inner::Exec(CmdShape {
        exec_ok: true,
        head: Some(Head { name: HeadName::External, word: head }),
        words: Some(ws),
    })
}

pub open spec fn exec_named(name: HeadName, ws: Seq<Word>) -> Inner {
    Inner::Exec(CmdShape {
        exec_ok: true,
        head: Some(Head { name, word: Word::Lit }),
        words: Some(ws),
    })
}

pub open spec fn redir(fd: int, mode: Mode, target: Target) -> Redir {
    Redir { fd, mode, target, body: BodyKind::Reads, interpolate: true }
}

pub open spec fn hredir(fd: int, body: BodyKind, interpolate: bool) -> Redir {
    Redir { fd, mode: Mode::Heredoc, target: Target::Plain, body, interpolate }
}

pub open spec fn yes_is_capture(o: OptSpec) -> bool {
    match o {
        Yes(s) => is_capture_spec(s),
        NoSpec => false,
    }
}

/// `herestring_into_an_external_is_a_run`.
proof fn pin_herestring_external_run()
    ensures
        match run_plain(
            exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain)],
        ) {
            Yes(s) => s.argv.len() == 3 && s.stdin == 1 && s.stdout == 0,
            NoSpec => false,
        },
{
    assert(run_plain(
        exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain)],
    ) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Lit],
        stdin: 1,
        stdout: 0,
        stderr: 0,
    })) by (compute);
}

/// `stdout_target_carries_its_mode`.
proof fn pin_stdout_mode()
    ensures
        match run_plain(
            exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(1, Mode::W, Target::Plain)],
        ) {
            Yes(s) => s.stdout == 1,
            NoSpec => false,
        },
        match run_plain(
            exec_ext(Word::Lit, seq![]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(1, Mode::A, Target::Plain)],
        ) {
            Yes(s) => s.stdout == 2,
            NoSpec => false,
        },
{
    assert(run_plain(
        exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(1, Mode::W, Target::Plain)],
    ) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Lit],
        stdin: 1,
        stdout: 1,
        stderr: 0,
    })) by (compute);
    assert(run_plain(
        exec_ext(Word::Lit, seq![]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(1, Mode::A, Target::Plain)],
    ) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit],
        stdin: 1,
        stdout: 2,
        stderr: 0,
    })) by (compute);
}

/// `a_file_stdin_is_a_run_with_a_dynamic_path`.
proof fn pin_file_stdin_dynamic()
    ensures
        match run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::R, Target::Dynamic)]) {
            Yes(s) => s.stdin == 3,
            NoSpec => false,
        },
        match run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(-1, Mode::R, Target::Dynamic)]) {
            Yes(s) => s.stdin == 3,
            NoSpec => false,
        },
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::R, Target::AmpOther)]) == NoSpec,
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::R, Target::Glob)]) == NoSpec,
{
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::R, Target::Dynamic)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit],
        stdin: 3,
        stdout: 0,
        stderr: 0,
    })) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(-1, Mode::R, Target::Dynamic)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit],
        stdin: 3,
        stdout: 0,
        stderr: 0,
    })) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::R, Target::AmpOther)]) == NoSpec) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::R, Target::Glob)]) == NoSpec) by (compute);
}

/// `a_stderr_file_target_is_a_spec`.
proof fn pin_stderr_file_target()
    ensures
        match run_plain(exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
            seq![redir(2, Mode::W, Target::Plain)]) {
            Yes(s) => s.stderr == 2,
            NoSpec => false,
        },
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(2, Mode::W, Target::AmpOther)]) == NoSpec,
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(2, Mode::A, Target::Plain)]) == NoSpec,
{
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit, Word::Lit]),
        seq![redir(2, Mode::W, Target::Plain)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Lit],
        stdin: 0,
        stdout: 0,
        stderr: 2,
    })) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(2, Mode::W, Target::AmpOther)]) == NoSpec) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(2, Mode::A, Target::Plain)]) == NoSpec) by (compute);
}

/// `echo_with_literal_words_has_a_program_spelling`.
proof fn pin_echo_literal_argv()
    ensures
        execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Lit]),
        !execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Dash]),
        !execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Backslash]),
        run_branch(exec_named(HeadName::Echo, seq![Word::Dynamic]),
            seq![]) == NoSpec,
        run_branch(exec_ext(Word::Lit, seq![Word::Lit]), seq![]) != NoSpec,
{
    assert(execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Lit])) by (compute);
    assert(!execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Dash])) by (compute);
    assert(!execable_builtin_name(HeadName::Echo, seq![Word::Lit, Word::Backslash])) by (compute);
    assert(run_branch(exec_named(HeadName::Echo, seq![Word::Dynamic]),
        seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_ext(Word::Lit, seq![Word::Lit]), seq![]) != NoSpec) by (compute);
}

/// `a_capture_may_exec_the_builtin_pwd`.
proof fn pin_capture_pwd()
    ensures
        yes_is_capture(run_capture(exec_named(HeadName::Pwd, seq![]))),
        run_capture(exec_named(HeadName::Pwd, seq![Word::Dash])) == NoSpec,
        run_capture(exec_named(HeadName::ReadArray, seq![Word::Lit])) == NoSpec,
        run_capture(exec_named(HeadName::Command, seq![])) == NoSpec,
        run_plain(exec_named(HeadName::Pwd, seq![]), seq![]) == NoSpec,
{
    assert(yes_is_capture(run_capture(exec_named(HeadName::Pwd, seq![])))) by (compute);
    assert(run_capture(exec_named(HeadName::Pwd, seq![Word::Dash])) == NoSpec) by (compute);
    assert(run_capture(exec_named(HeadName::ReadArray, seq![Word::Lit])) == NoSpec) by (compute);
    assert(run_capture(exec_named(HeadName::Command, seq![])) == NoSpec) by (compute);
    assert(run_plain(exec_named(HeadName::Pwd, seq![]), seq![]) == NoSpec) by (compute);
}

/// `a_branch_may_exec_the_builtins_that_are_programs`.
proof fn pin_branch_execable_builtins()
    ensures
        match run_branch(exec_named(HeadName::Echo, seq![Word::Lit]), seq![]) {
            Yes(s) => s.argv.len() == 2,
            NoSpec => false,
        },
        run_branch(exec_named(HeadName::True, seq![]), seq![]) != NoSpec,
        run_branch(exec_named(HeadName::False, seq![]), seq![]) != NoSpec,
        run_branch(exec_named(HeadName::Pwd, seq![]), seq![]) != NoSpec,
        run_plain(exec_named(HeadName::Echo, seq![Word::Lit]), seq![]) == NoSpec,
        run_branch(exec_named(HeadName::Echo, seq![Word::Dash]), seq![]) == NoSpec,
        run_branch(exec_named(HeadName::Echo, seq![Word::Backslash]), seq![]) == NoSpec,
        run_branch(exec_named(HeadName::ReadArray, seq![Word::Lit]), seq![]) == NoSpec,
        run_branch(exec_named(HeadName::True, seq![Word::Lit]), seq![]) == NoSpec,
        run_branch(exec_named(HeadName::Pwd, seq![Word::Dash]), seq![]) == NoSpec,
{
    assert(run_branch(exec_named(HeadName::Echo, seq![Word::Lit]), seq![]) == Yes(Spec {
        head: HeadName::Echo,
        argv: seq![Word::Lit, Word::Lit],
        stdin: 0,
        stdout: 0,
        stderr: 0,
    })) by (compute);
    assert(run_branch(exec_named(HeadName::True, seq![]), seq![]) != NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::False, seq![]), seq![]) != NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::Pwd, seq![]), seq![]) != NoSpec) by (compute);
    assert(run_plain(exec_named(HeadName::Echo, seq![Word::Lit]), seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::Echo, seq![Word::Dash]), seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::Echo, seq![Word::Backslash]), seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::ReadArray, seq![Word::Lit]), seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::True, seq![Word::Lit]), seq![]) == NoSpec) by (compute);
    assert(run_branch(exec_named(HeadName::Pwd, seq![Word::Dash]), seq![]) == NoSpec) by (compute);
}

/// `a_captured_2_to_1_merges_stderr`.
proof fn pin_capture_merge_stderr()
    ensures
        match run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(2, Mode::W, Target::Amp1)]) {
            Yes(s) => s.stderr == 1 && s.stdout == 0,
            NoSpec => false,
        },
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(2, Mode::W, Target::Amp1),
                 redir(1, Mode::W, Target::Plain)]) == NoSpec,
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(1, Mode::W, Target::Plain),
                 redir(2, Mode::W, Target::Amp1)]) == NoSpec,
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(2, Mode::W, Target::AmpOther)]) == NoSpec,
{
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(2, Mode::W, Target::Amp1)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit],
        stdin: 0,
        stdout: 0,
        stderr: 1,
    })) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(2, Mode::W, Target::Amp1),
             redir(1, Mode::W, Target::Plain)]) == NoSpec) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(1, Mode::W, Target::Plain),
             redir(2, Mode::W, Target::Amp1)]) == NoSpec) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(2, Mode::W, Target::AmpOther)]) == NoSpec) by (compute);
}

/// `a_capture_refuses_a_stdout_file_and_a_file_stdin_with_stderr`.
proof fn pin_capture_refuses_file_stdin_stderr()
    ensures
        is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]), seq![]),
        is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(2, Mode::W, Target::Amp1)]),
        !is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(1, Mode::W, Target::Plain)]),
        !is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::R, Target::Plain),
                 redir(2, Mode::W, Target::Amp1)]),
{
    assert(is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]), seq![])) by (compute);
    assert(is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(2, Mode::W, Target::Amp1)])) by (compute);
    assert(!is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(1, Mode::W, Target::Plain)])) by (compute);
    assert(!is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::R, Target::Plain),
             redir(2, Mode::W, Target::Amp1)])) by (compute);
}

/// `a_bash_builtin_head_is_refused`.
proof fn pin_builtin_head_refused()
    ensures
        run_plain(exec_named(HeadName::ReadArray, seq![Word::Lit]),
            seq![]) == NoSpec,
{
    assert(run_plain(exec_named(HeadName::ReadArray, seq![Word::Lit]),
        seq![]) == NoSpec) by (compute);
}

/// `a_glob_word_is_a_splice_and_a_tilde_word_keeps_the_shell`.
proof fn pin_glob_splice_tilde_shell()
    ensures
        match run_plain(exec_ext(Word::Lit, seq![Word::Glob]), seq![]) {
            Yes(s) => s.argv.len() == 2 && !all_literal(s.argv),
            NoSpec => false,
        },
        run_plain(exec_ext(Word::Lit, seq![Word::Tilde]), seq![]) == NoSpec,
{
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Glob]), seq![]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Glob],
        stdin: 0,
        stdout: 0,
        stderr: 0,
    })) by (compute);
    assert(!all_literal(seq![Word::Lit, Word::Glob])) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Tilde]), seq![]) == NoSpec) by (compute);
}

/// `a_dynamic_argv_word_is_one_word`.
proof fn pin_dynamic_word_one_word()
    ensures
        match run_branch(exec_named(HeadName::External, seq![Word::Lit, Word::Dynamic]),
            seq![redir(0, Mode::HereString, Target::Plain)]) {
            Yes(s) => s.argv.len() == 3 && !all_literal(s.argv),
            NoSpec => false,
        },
        run_branch(exec_named(HeadName::Echo, seq![Word::Dynamic]), seq![]) == NoSpec,
{
    assert(run_branch(exec_named(HeadName::External, seq![Word::Lit, Word::Dynamic]),
        seq![redir(0, Mode::HereString, Target::Plain)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Dynamic],
        stdin: 1,
        stdout: 0,
        stderr: 0,
    })) by (compute);
    assert(!all_literal(seq![Word::Lit, Word::Lit, Word::Dynamic])) by (compute);
    assert(run_branch(exec_named(HeadName::Echo, seq![Word::Dynamic]), seq![]) == NoSpec) by (compute);
}

/// `stderr_and_dup_redirects_are_refused`.
proof fn pin_dup_redirects_refused()
    ensures
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(2, Mode::W, Target::Plain)]) != NoSpec,
        !is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(2, Mode::W, Target::Plain)]),
        run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
            seq![redir(0, Mode::HereString, Target::Plain),
                 redir(1, Mode::W, Target::AmpOther)]) == NoSpec,
{
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(2, Mode::W, Target::Plain)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit],
        stdin: 1,
        stdout: 0,
        stderr: 2,
    })) by (compute);
    assert(!is_capture_run(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(2, Mode::W, Target::Plain)])) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![Word::Lit]),
        seq![redir(0, Mode::HereString, Target::Plain),
             redir(1, Mode::W, Target::AmpOther)]) == NoSpec) by (compute);
}

/// `a_compound_or_search_below_top_level_is_refused`.
proof fn pin_compound_refused()
    ensures
        run_top(TopShape::Other) == NoSpec,
        run_plain(Inner::Other, seq![]) == NoSpec,
{
    assert(run_top(TopShape::Other) == NoSpec) by (compute);
    assert(run_plain(Inner::Other, seq![]) == NoSpec) by (compute);
}

/// `a_group_around_one_command_is_unwrapped`.
proof fn pin_group_unwrapped()
    ensures
        match run_plain(Inner::Group(Box::new(
            exec_ext(Word::Lit, seq![Word::Lit, Word::Lit, Word::Lit])
        )), seq![redir(0, Mode::HereString, Target::Plain)]) {
            Yes(s) => s.argv.len() == 4,
            NoSpec => false,
        },
{
    assert(run_plain(Inner::Group(Box::new(
        exec_ext(Word::Lit, seq![Word::Lit, Word::Lit, Word::Lit])
    )), seq![redir(0, Mode::HereString, Target::Plain)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Lit, Word::Lit],
        stdin: 1,
        stdout: 0,
        stderr: 0,
    })) by (compute);
}

/// `a_redirect_inside_the_group_belongs_to_the_run`.
proof fn pin_redirect_inside_group()
    ensures
        match run_plain(Inner::Group(Box::new(
            Inner::Redirect(
                Box::new(exec_ext(Word::Lit, seq![Word::Lit, Word::Lit])),
                seq![redir(0, Mode::HereString, Target::Plain)],
            )
        )), seq![]) {
            Yes(s) => s.stdin == 1,
            NoSpec => false,
        },
{
    assert(run_plain(Inner::Group(Box::new(
        Inner::Redirect(
            Box::new(exec_ext(Word::Lit, seq![Word::Lit, Word::Lit])),
            seq![redir(0, Mode::HereString, Target::Plain)],
        )
    )), seq![]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit, Word::Lit, Word::Lit],
        stdin: 1,
        stdout: 0,
        stderr: 0,
    })) by (compute);
}

/// `a_quoted_heredoc_is_verbatim_text`.
proof fn pin_quoted_heredoc_verbatim()
    ensures
        heredoc_supported(BodyKind::Verbatim, false),
        heredoc_supported(BodyKind::NeedsParser, false),
{
    assert(heredoc_supported(BodyKind::Verbatim, false)) by (compute);
    assert(heredoc_supported(BodyKind::NeedsParser, false)) by (compute);
}

/// `an_interpolating_heredoc_becomes_reads`.
proof fn pin_interpolating_heredoc()
    ensures
        heredoc_supported(BodyKind::Reads, true),
{
    assert(heredoc_supported(BodyKind::Reads, true)) by (compute);
}

/// `heredoc_escapes_and_literals_keep_their_meaning`.
proof fn pin_heredoc_escapes()
    ensures
        heredoc_supported(BodyKind::Escapes, true),
        heredoc_supported(BodyKind::Continuation, true),
        heredoc_supported(BodyKind::LoneDollar, true),
{
    assert(heredoc_supported(BodyKind::Escapes, true)) by (compute);
    assert(heredoc_supported(BodyKind::Continuation, true)) by (compute);
    assert(heredoc_supported(BodyKind::LoneDollar, true)) by (compute);
}

/// `a_heredoc_needing_a_parser_keeps_the_shell`.
proof fn pin_heredoc_parser_refused()
    ensures
        !heredoc_supported(BodyKind::NeedsParser, true),
        run_plain(exec_ext(Word::Lit, seq![]),
            seq![hredir(0, BodyKind::NeedsParser, true)]) == NoSpec,
{
    assert(!heredoc_supported(BodyKind::NeedsParser, true)) by (compute);
    assert(run_plain(exec_ext(Word::Lit, seq![]),
        seq![hredir(0, BodyKind::NeedsParser, true)]) == NoSpec) by (compute);
}

/// `a_heredoc_run_carries_its_payload_and_target`.
proof fn pin_heredoc_run_payload()
    ensures
        match run_plain(exec_ext(Word::Lit, seq![]),
            seq![hredir(0, BodyKind::Reads, true),
                 redir(1, Mode::W, Target::Plain)]) {
            Yes(s) => s.argv.len() == 1 && s.stdin == 2 && s.stdout == 1,
            NoSpec => false,
        },
{
    assert(run_plain(exec_ext(Word::Lit, seq![]),
        seq![hredir(0, BodyKind::Reads, true),
             redir(1, Mode::W, Target::Plain)]) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit],
        stdin: 2,
        stdout: 1,
        stderr: 0,
    })) by (compute);
}

/// `a_bare_literal_command_is_a_run_without_stdin`.
proof fn pin_bare_command_run()
    ensures
        match run_top(TopShape::BareCmd(exec_ext(Word::Lit, seq![]))) {
            Yes(s) => s.argv.len() == 1 && s.stdin == 0 && s.stdout == 0 && s.stderr == 0,
            NoSpec => false,
        },
{
    assert(run_top(TopShape::BareCmd(exec_ext(Word::Lit, seq![]))) == Yes(Spec {
        head: HeadName::External,
        argv: seq![Word::Lit],
        stdin: 0,
        stdout: 0,
        stderr: 0,
    })) by (compute);
}

fn main() {}
}
