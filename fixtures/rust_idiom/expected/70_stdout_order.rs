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

fn __sh_pipe<W: AsRef<str>>(stages: &[&[W]], input: Option<&[u8]>, sink: Option<&mut Vec<u8>>, line: u32) -> i32 {
    // The emitted program owns the pipeline: every stage is spawned right
    // here and the stages are connected with REAL OS pipes, so nothing is
    // handed back to a shell. SIGPIPE works because the kernel closes the
    // read end â buffering a stage's bytes in a Vec between stages would
    // deadlock `yes | head`.
    if stages.is_empty() { return 0; }
    let mut input = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.clone();
    if input.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            input = Some(d);
        }
    }
    let mut sink = sink;
    let want_out = sink.is_some()
        || __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some()
        || __SH_VARS.with(|v| v.borrow().outfile.borrow().is_some());
    let last = stages.len() - 1;
    if sink.is_none() && !want_out {
        // the final stage inherits fd 1 raw: flush Rust's buffered stdout
        // BEFORE spawning, so a `print!` written before the pipeline (no
        // trailing newline, so the LineWriter still holds it) reaches fd 1
        // ahead of the child's bytes, exactly as bash interleaves them
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    let mut prev: Option<std::process::ChildStdout> = None;
    // one entry per stage, in stage order â a stage that never STARTED
    // (spawn error) still has one, because bash's PIPESTATUS is one-for-one
    // with the stages whether they ran or not
    let mut statuses: Vec<i32> = vec![0; stages.len()];
    let mut started: Vec<(usize, std::process::Child)> = Vec::new();
    for (i, argv) in stages.iter().enumerate() {
        let Some(prog) = argv.first() else { continue; };
        let mut c = std::process::Command::new(prog.as_ref());
        for a in &argv[1..] { c.arg(a.as_ref()); }
        if i == 0 {
            if input.is_some() {
                c.stdin(std::process::Stdio::piped());
            } else if let Some(p) = &stdin_path {
                // the child must see the REAL device fd (`tty < /dev/pts/5`
                // needs isatty, which a byte pipe lacks)
                if let Ok(f) = std::fs::File::open(p) { c.stdin(std::process::Stdio::from(f)); }
            }
        } else if let Some(p) = prev.take() {
            // the previous stage's write end moves into this child, so our
            // own copy is dropped and the reader sees EOF
            c.stdin(std::process::Stdio::from(p));
        } else {
            // an earlier stage never started: its output is EMPTY, so this
            // one sees EOF â not our own stdin (`nosuch | cat` prints
            // nothing and exits 0, exactly as bash does)
            c.stdin(std::process::Stdio::null());
        }
        if i < last || sink.is_some() || want_out { c.stdout(std::process::Stdio::piped()); }
        match c.spawn() {
            Ok(mut ch) => {
                if i == 0 {
                    if let Some(data) = input.take() {
                        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
                    }
                }
                if i < last { prev = ch.stdout.take(); }
                started.push((i, ch));
            }
            // the stage never ran: classify it, keep going (bash runs the
            // later stages), and leave its status where PIPESTATUS wants it
            Err(e) => { statuses[i] = __sh_spawn_status(prog.as_ref(), &e, line); }
        }
    }
    let mut out = Vec::new();
    if sink.is_some() || want_out {
        // read the tail BEFORE waiting: a stage that keeps writing would
        // block on a full pipe otherwise
        if let Some(mut so) = started.last_mut().and_then(|(_, c)| c.stdout.take()) {
            let _ = std::io::Read::read_to_end(&mut so, &mut out);
        }
    }
    for (pos, ch) in &mut started {
        if let Ok(s) = ch.wait() { statuses[*pos] = __sh_status(s); }
    }
    {
        // ONE method call on the cell, not a named guard: the state store is
        // a single mutex, so a guard bound to a `let` and then used across
        // other statements would be a guard whose scope owns the whole lock
        // (`let mut ps = â¦lock()â¦` also cannot move a Vec field out of it).
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.extend_from_slice(&statuses);
    }
    if !out.is_empty() {
        let mut used = false;
        if let Some(b) = sink.as_mut() { b.extend_from_slice(&out); used = true; }
        if !used {
            __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        }
        if !used {
            if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    statuses.last().copied().unwrap_or(0)
}

fn __sh_run_argv<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let rc = __sh_exec(argv, None, false, line);
    // a simple command's PIPESTATUS is exactly its own status
    __sh_set_pipestatus(&[rc]);
    rc
}

/// `cmd 2>&1` â the same direct exec with the child's stderr pointed at its
/// own stdout (`__sh_exec`'s `merge_err`), not a `2>&1` suffix on a shell
/// string.
fn __sh_run_argv_err<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let rc = __sh_exec(argv, None, true, line);
    __sh_set_pipestatus(&[rc]);
    rc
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

fn __sh_wait_all() {
    let hs = std::mem::take(&mut __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).bg);
    for (_, mut h) in hs { let _ = h.wait(); }
    let ths = std::mem::take(&mut __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).bgthreads);
    for th in ths { let _ = th.join(); }
}

/// `cmd &` for a program the renderer can name: a real child of the program
/// itself, no shell string in between (the pid/`wait` bookkeeping is the
/// same as [`__sh_bg`]'s).
fn __sh_bg_argv<W: AsRef<str>>(argv: &[W]) {
    let Some(prog) = argv.first() else { return };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    // The child inherits fd 1 raw and may write while this program still
    // holds buffered stdout, so a `printf 'x'` (no trailing newline) written
    // BEFORE the fork must reach fd 1 first.
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if let Ok(ch) = c.spawn() {
        let pid = ch.id();
        __SH_CELLS.bgpid.store(i32::try_from(pid).unwrap_or(i32::MAX), Ordering::SeqCst);
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).bg.push((pid, ch));
    }
}

fn __sh_run_traps() {
    let mut hs = std::mem::take(&mut __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).traps);
    // a lowered handler runs IN this shell: it reads and writes the same
    // store, exactly where bash runs the trap
    for h in &mut hs {
        h();
    }
}

/// `exit N`: flush the program's own buffered stdout, then leave the process.
///
/// bash has already written its own bytes when it exits, and the emitted
/// program's last `print!` may still sit in Rust's line buffer, so this flush
/// is the ordering rule applied to the exit path (the same rule every spawn
/// site follows). The `i32` return type is deliberate: `std::process::exit`
/// diverges, and a divergent statement would make the rest of the emitted
/// `fn main` â the epilogue that runs traps and stores `$?` â `unreachable_code`
/// under the gate's `-D warnings`. Spelled through a call that *types* as
/// `i32`, `exit` can appear anywhere in a statement list and the compiler
/// checks what it checked before.
fn __sh_exit(code: i32) -> i32 {
    let _ = std::io::Write::flush(&mut std::io::stdout());
    std::process::exit(code)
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
    traps: Vec<Box<dyn FnMut() + Send>>,
    bg: Vec<(u32, std::process::Child)>,
    bgthreads: Vec<std::thread::JoinHandle<()>>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
    stdin: None,
    stdin_path: None,
    pipestatus: Vec::new(),
    traps: Vec::new(),
    bg: Vec::new(),
    bgthreads: Vec::new(),
});

/// Every scalar runtime cell this program uses, in ONE static: the
/// status register (`$?`), the background pid and the arithmetic flags.
/// They are ATOMICS on purpose: a status read must never take a lock,
/// and an arith flag is read from expressions that may already hold the
/// variable store's borrow - so this cell is lock-free and process-wide,
/// and deliberately NOT part of the subshell snapshot.
struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
    bgpid: std::sync::atomic::AtomicI32,
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    bgpid: std::sync::atomic::AtomicI32::new(0),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    {
        let __oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::File::create("f.txt").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["bgline\n"]], false);
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __oldout);
    }
    __sh_print_words(&[&["A1:"]], false);
    __sh_bg_argv(&["cat", "f.txt"]);
    __sh_wait_all();
    __sh_print_words(&[&["A2\n"]], false);
    match std::fs::File::open("f.txt") {
        Ok(__sh_f) => {
            for __cl1 in std::io::BufRead::lines(std::io::BufReader::new(__sh_f)).map_while(std::result::Result::ok) {
                __sh_v_set_s("__cl1", __cl1);
                __sh_print_words::<Word>(&[&[__sh_v_s("__cl1").into()]], true);
                __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            }
        }
        Err(_) => { __SH_CELLS.rc.store(1, Ordering::SeqCst); }
    }
    __sh_print_words(&[&["B1:"]], false);
    __sh_print_words(&[&["B2\n"]], false);
    __sh_print_words(&[&["C1:"]], false);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf0: Vec<u8> = Vec::new();
    {
    let __sh_oldout1 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["pipe\n"]], false);
    __sh_pbuf0 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_oldout1);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_CELLS.rc.load(Ordering::SeqCst));
}
    __SH_CELLS.rc.store(__sh_pipe(&[&["cat"]], Some(&__sh_pbuf0), None, 0), Ordering::SeqCst);
    __sh_print_words(&[&["C2\n"]], false);
    __sh_print_words(&[&["D1:"]], false);
    __sh_v_set_s("v", {
    let __cap_oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __sh_print_words(&[&["sub\n"]], false);
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
});
    __sh_print_words::<Word>(&[&[format!("D2:{}\n", __sh_v_s("v")).into()]], false);
    __sh_print_words(&[&["E1:"]], false);
    __SH_CELLS.rc.store(__sh_run_argv_err(&["cat", "no_such_file"], 27), Ordering::SeqCst);
    __sh_print_words(&[&["E2\n"]], false);
    __sh_print_words(&[&["F1:"]], false);
    match std::fs::File::open("f.txt") {
        Ok(__sh_f) => {
            for __cl2 in std::io::BufRead::lines(std::io::BufReader::new(__sh_f)).map_while(std::result::Result::ok) {
                __sh_v_set_s("__cl2", __cl2);
                __sh_print_words::<Word>(&[&[__sh_v_s("__cl2").into()]], true);
                __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            }
        }
        Err(_) => { __SH_CELLS.rc.store(1, Ordering::SeqCst); }
    }
    __sh_print_words(&[&["F2:"]], false);
    match std::fs::File::open("f.txt") {
        Ok(__sh_f) => {
            for __cl3 in std::io::BufRead::lines(std::io::BufReader::new(__sh_f)).map_while(std::result::Result::ok) {
                __sh_v_set_s("__cl3", __cl3);
                __sh_print_words::<Word>(&[&[__sh_v_s("__cl3").into()]], true);
                __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            }
        }
        Err(_) => { __SH_CELLS.rc.store(1, Ordering::SeqCst); }
    }
    __sh_print_words(&[&["F3\n"]], false);
    __SH_CELLS.rc.store(__sh_run_argv(&["rm", "-f", "f.txt"], 37), Ordering::SeqCst);
    __sh_print_words(&[&["G1:"]], false);
    __sh_run_traps();
    __sh_exit(3);
    std::process::exit(__SH_CELLS.rc.load(Ordering::SeqCst));
}