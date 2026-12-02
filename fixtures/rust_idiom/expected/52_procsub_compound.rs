use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;




thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new(), ro_trip: false }); }


fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool) {
    // no echo in this program used -e: there is no unescape arm and no
    // `__sh_echo_esc` dependency, and no argument to pass for one.
    // a word's `$((â¦))` arith expansion FAILED (an empty positional
    // makes the expanded text a syntax error) â bash suppresses the
    // WHOLE simple command, not just the word
    if __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst) { return; }
    let mut s = String::new();
    let mut first = true;
    for w in ws {
        // `w: &&[W]`: iterate the slice itself (not `.iter()`, which is the
        // same thing written louder)
        for x in *w {
            if !first { s.push(' '); }
            first = false;
            s.push_str(x.as_ref());
        }
    }
    if nl { s.push('\n'); }
    let mut used = false;
    __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

/// The ONE direct-exec primitive. Every site the renderer can spell as an argv
/// â a static word list, `cat f.txt &`, a `2>&1` on an external command â
/// spawns the program the script actually names, through `Command`/`Stdio`,
/// and never a `bash -c` shell string. It carries what the shell-out carried:
/// a stdin buffer (`<<<`, a pipeline stage), bash's 127/126 diagnostic naming
/// the source line, the redirect sink `__SH_OUTFILE_TL`/`__SH_OUT` honours,
/// and `merge_err` for `2>&1` â a REAL dup of the child's fd 1, so the two
/// streams interleave in write order instead of being concatenated.
fn __sh_exec<W: AsRef<str>>(argv: &[W], input: Option<&[u8]>, merge_err: bool, line: u32) -> i32 {
    let Some(prog) = argv.first() else { return 0 };
    let prog = prog.as_ref();
    // a shell-out inside a native stage inherits the stage's stdin
    let mut want_in = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.clone();
    if want_in.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            want_in = Some(d);
        }
    }
    let want_out = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some() || __SH_VARS.with(|v| v.borrow().outfile.borrow().is_some());
    let mut c = std::process::Command::new(prog);
    for a in &argv[1..] { c.arg(a.as_ref()); }
    if !want_out {
        // the child inherits fd 1 raw â flush Rust's buffered stdout first so
        // a `print!` written before it reaches fd 1 ahead of the child's bytes
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if want_in.is_none() {
        if let Some(p) = &stdin_path {
            // the child must see the REAL device fd (`tty < /dev/pts/5`)
            if let Ok(f) = std::fs::File::open(p) {
                c.stdin(std::process::Stdio::from(f));
            }
        }
    }
    if want_in.is_some() { c.stdin(std::process::Stdio::piped()); }
    // `2>&1`: the child's fd 2 must be the SAME sink as its fd 1. Capturing
    // uses one socket for both (so the bytes keep write order); inherited
    // stdout duplicates our own fd 1 onto the child's fd 2.
    let mut merged: Option<std::os::unix::net::UnixStream> = None;
    // unix dups one sink into both fds, so no separate stderr pipe exists
    #[cfg(unix)]
    let err_piped = false;
    #[cfg(not(unix))]
    let mut err_piped = false;
    if merge_err {
        #[cfg(unix)]
        {
            if want_out {
                if let Ok((a, b)) = std::os::unix::net::UnixStream::pair() {
                    if let Ok(a2) = a.try_clone() {
                        // `Stdio` takes the pipeline as an fd; both ends go to
                        // the child, so its fd 1 and fd 2 are the SAME pipe
                        c.stdout(std::process::Stdio::from(std::os::fd::OwnedFd::from(a)));
                        c.stderr(std::process::Stdio::from(std::os::fd::OwnedFd::from(a2)));
                        merged = Some(b);
                    }
                }
            } else {
                use std::os::fd::AsFd as _;
                if let Ok(fd) = std::io::stdout().as_fd().try_clone_to_owned() {
                    c.stderr(std::process::Stdio::from(fd));
                }
            }
        }
        #[cfg(not(unix))]
        {
            // no dup here: two pipes, stderr's bytes appended after stdout's
            // (the write order of the two streams is only exact on unix)
            c.stderr(std::process::Stdio::piped());
            err_piped = true;
        }
    }
    let mut ch = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return __sh_spawn_status(prog, &e, line),
    };
    if let Some(data) = want_in {
        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
    }
    let mut out = Vec::new();
    if let Some(mut m) = merged.take() {
        let _ = std::io::Read::read_to_end(&mut m, &mut out);
    } else if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    if err_piped {
        if let Some(mut se) = ch.stderr.take() {
            let mut e = Vec::new();
            let _ = std::io::Read::read_to_end(&mut se, &mut e);
            out.extend_from_slice(&e);
        }
    }
    let rc = ch.wait().map_or(1, __sh_status);
    if !out.is_empty() {
        let mut used = false;
        __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        if !used {
            if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    rc
}

fn __sh_run_argv<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let rc = __sh_exec(argv, None, false, line);
    // a simple command's PIPESTATUS is exactly its own status
    __sh_set_pipestatus(&[rc]);
    rc
}

fn __sh_readline() -> (String, bool) {
    let mut buf: Vec<u8> = Vec::new();
    let mut one = [0u8; 1];
    let mut any = false;
    let src: Box<dyn std::io::Read + Send> = match __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take() {
        Some(r) => r,
        None => Box::new(std::io::stdin()),
    };
    let mut r = src;
    loop {
        match r.read(&mut one) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if one[0] == b'\n' { any = true; break; }
                buf.push(one[0]);
                any = true;
            }
        }
    }
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(r);
    (String::from_utf8_lossy(&buf).into_owned(), any)
}

fn __sh_read_fields<'a>(line: &'a str, ifs: &str, n: usize) -> Vec<&'a str> {
    // The fields are SLICES of the line, not copies: `read -r a b` only ever
    // splits text it already holds, so the words borrow it (`&'a str`) instead
    // of allocating a `String` per field. The last field is the remainder.
    if n <= 1 || ifs.is_empty() { return vec![line]; }
    let ws = ifs.chars().all(|c| c == ' ' || c == '\t' || c == '\n');
    let ch: Vec<char> = line.chars().collect();
    // byte offset of every char, plus the end of the string
    let mut starts: Vec<usize> = line.char_indices().map(|(i, _)| i).collect();
    starts.push(line.len());
    let at = |i: usize| -> usize { starts[i.min(starts.len() - 1)] };
    let is_sep = |c: char| ifs.contains(c);
    let mut fields: Vec<&'a str> = Vec::new();
    let mut i = 0;
    while i < ch.len() && is_sep(ch[i]) { i += 1; }
    while fields.len() + 1 < n && i < ch.len() {
        let start = i;
        while i < ch.len() && !is_sep(ch[i]) { i += 1; }
        fields.push(&line[at(start)..at(i)]);
        if i >= ch.len() { break; }
        i += 1;
        if ws { while i < ch.len() && is_sep(ch[i]) { i += 1; } }
    }
    fields.push(&line[at(i)..]);
    fields
}

/// The bash number for a finished child: its exit code, or `128 + signal`
/// when a signal killed it (`kill -TERM $$` in a stage is 143, not 1).
fn __sh_status(exit: std::process::ExitStatus) -> i32 {
    if let Some(c) = exit.code() { return c; }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(s) = exit.signal() { return 128 + s; }
    }
    1
}
/// The bash classification of a spawn that never started: 127 when the
/// command was not found, 126 when it exists but cannot be executed, 1 for
/// any other failure â plus the diagnostic bash prints for it, which names
/// the source line the statement came from (`line` is 0 when the IR carried
/// no line, and the prefix then omits it rather than printing a wrong one).
fn __sh_spawn_status(prog: &str, err: &std::io::Error, line: u32) -> i32 {
    use std::io::ErrorKind;
    // bash separates the two NotFound cases: a bare name is looked up on
    // PATH and reported as "command not found", a path (`./x`) is opened
    // and reported with the system's wording.
    // the three bash wordings are BORROWED constants, not allocations: the
    // message is only ever printed
    let what: std::borrow::Cow<'_, str> = match err.kind() {
        ErrorKind::NotFound if prog.contains('/') => "No such file or directory".into(),
        ErrorKind::NotFound => "command not found".into(),
        ErrorKind::PermissionDenied => "Permission denied".into(),
        _ => err.to_string().into(),
    };
    let who = std::env::args().next().unwrap_or_default();
    if line > 0 {
        eprintln!("{who}: line {line}: {prog}: {what}");
    } else {
        eprintln!("{who}: {prog}: {what}");
    }
    match err.kind() {
        ErrorKind::NotFound => 127,
        ErrorKind::PermissionDenied => 126,
        _ => 1,
    }
}
/// Record the statuses of the command that just ran. Bash gives PIPESTATUS
/// one entry per pipeline stage and exactly one for a simple command, so
/// this REPLACES the recorded list rather than appending to it.
fn __sh_set_pipestatus(rs: &[i32]) {
    // ONE expression, no named guard: the state store is a single mutex, so a
    // guard bound to a `let` and then read field-by-field would be a guard
    // whose scope owns the whole lock (and a move out of its `pipestatus`).
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus = rs.to_vec();
}

/// One stored value: the shell-visible text plus whichever typed payload
/// the renderer chose for the name. `text` reads every payload, so the value
/// type is complete in every program without a dead field.
#[derive(Clone, Default)]
struct __ShVal {
    s: String,
    int: Option<i64>,
    words: Option<Vec<Word>>,
    ints: Option<Vec<i64>>,
    assoc: Option<std::collections::BTreeMap<String, String>>,
}
impl __ShVal {
    /// The shell-visible text. A string payload is BORROWED â the store hands
    /// out a `&str` instead of cloning the `String` it owns â while a typed
    /// payload (int, word list, assoc map) has no text form to borrow and is
    /// materialized. `Cow` is the honest type for that split, not a
    /// convenience: the caller decides whether it needs an owned `String`.
    fn text(&self) -> std::borrow::Cow<'_, str> {
        if let Some(n) = self.int { return std::borrow::Cow::Owned(n.to_string()); }
        if let Some(v) = &self.ints { return std::borrow::Cow::Owned(v.first().map(ToString::to_string).unwrap_or_default()); }
        if let Some(w) = &self.words { return std::borrow::Cow::Owned(w.first().map(ToString::to_string).unwrap_or_default()); }
        if let Some(m) = &self.assoc { return std::borrow::Cow::Owned(m.get("0").cloned().unwrap_or_default()); }
        std::borrow::Cow::Borrowed(&self.s)
    }
}

/// One store entry: the value plus the two attributes a shell keeps per
/// name (exported, readonly). The store is the ONE home of every variable
/// the promotion slice could not turn into a `let`.
#[derive(Clone)]
struct __ShVar {
    val: __ShVal,
    exported: bool,
}
impl __ShVar {
    fn empty() -> __ShVar {
        __ShVar { val: __ShVal::default(), exported: false }
    }
}

/// The store itself: every unpromoted name plus the one piece of `$?`-adjacent
/// state a refused write leaves behind. `ro_trip` is consumed by the next
/// status write, so `$?` is 1 exactly until the next command runs â what bash
/// reports for a failed assignment (`x=1` on a readonly name).
#[derive(Clone)]
struct __ShStore {
    outfile: std::rc::Rc<std::cell::RefCell<Option<std::fs::File>>>,
    vars: std::collections::BTreeMap<String, __ShVar>,
    ro_trip: bool,
}
fn __sh_v_get(name: &str) -> Option<__ShVar> {
    __SH_VARS.with(|s| s.borrow().vars.get(name).cloned())
}

fn __sh_v_put(name: &str, val: __ShVal) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty);
        e.val = val;
        if e.exported {
            let t = e.val.text();
            std::env::set_var(name, t.as_ref());
        }
    });
}

fn __sh_v_rc_trip() -> bool {
    __SH_VARS.with(|s| std::mem::replace(&mut s.borrow_mut().ro_trip, false))
}

fn __sh_v_s(name: &str) -> String {
    match __sh_v_get(name) { Some(v) => v.val.text().into_owned(), None => String::new() }
}
fn __sh_v_set_s(name: &str, v: impl Into<String>) {
    __sh_v_put(name, __ShVal { s: v.into(), ..__ShVal::default() });
}


/// Every piece of shell runtime state, behind ONE lock. The fields are
/// exactly the ones this program uses: an unused field would be dead code.
struct __ShState {
    out: Option<Vec<u8>>,
    stdin: Option<Box<dyn std::io::Read + Send>>,
    stdin_path: Option<std::path::PathBuf>,
    pipestatus: Vec<i32>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
    stdin: None,
    stdin_path: None,
    pipestatus: Vec::new(),
});

/// Every scalar runtime cell this program uses, in ONE static: the
/// status register (`$?`), the background pid and the arithmetic flags.
/// They are ATOMICS on purpose: a status read must never take a lock,
/// and an arith flag is read from expressions that may already hold the
/// variable store's borrow - so this cell is lock-free and process-wide,
/// and deliberately NOT part of the subshell snapshot.
struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    __sh_v_set_s("__ps_tmp0", {
    let __cap_oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_CELLS.rc.store(__sh_run_argv(&["mktemp"], 0), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
});
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    {
        let __oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::File::create(__sh_v_s("__ps_tmp0").as_str()).or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["one\n"]], false);
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __oldout);
    }
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        let __oldinp = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = std::fs::File::open(__sh_v_s("__ps_tmp0").as_str()).or_else(|_| std::fs::File::open("/dev/null")).ok().map(|f| Box::new(f) as Box<dyn std::io::Read + Send>);
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = Some(std::path::PathBuf::from(__sh_v_s("__ps_tmp0").as_str()));
        while {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("line", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
} {
        }
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = __oldinp;
    }
    __SH_CELLS.rc.store(__sh_run_argv::<Word>(&["rm".into(), "-f".into(), __sh_v_s("__ps_tmp0").into()], 0), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]], true);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}
/// The field separator a split uses, read at RUN time as bash does.
///
/// An UNSET `IFS` means the default three whitespace characters; an EMPTY one
/// disables word splitting entirely (the split helpers already return the word
/// unchanged for an empty separator); anything else (a script's `IFS=:`) is the
/// separator set. `IFS` is on the promotion poison list, so it is always the
/// store's entry and this read can never be shadowed by a `let`.
fn __sh_ifs() -> std::borrow::Cow<'static, str> {
    // a BORROWED default: the unset case allocates nothing at all, and the
    // call sites take `&__sh_ifs()` as the `&str` they need
    if __sh_v_get("IFS").is_some() {
        std::borrow::Cow::Owned(__sh_v_s("IFS"))
    } else {
        std::borrow::Cow::Borrowed(" \t\n")
    }
}