use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;


thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }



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
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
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
    let want_out = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some() || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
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
        __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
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
        || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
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
            __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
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
/// `PIPESTATUS` as a word list. It is runtime state, not a shell variable:
/// reading it must not drag in the variable store (a program whose only
/// variable-shaped state is PIPESTATUS has no store at all).
fn __sh_ps_words() -> Vec<Word> {
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.iter().map(|n| Word::Owned(n.to_string())).collect()
}
/// `PIPESTATUS[i]` â bash's bounds rule: an index outside the list reads 0
/// (the list is never empty for a program that reads it, and a negative
/// index is out of range, not a from-the-end read).
fn __sh_ps_at(i: i64) -> i64 {
    // out of range reads 0 (bash's rule: a negative index is not a
    // from-the-end read), and the guard never leaves this expression â the
    // state store is ONE mutex. `TryFrom`, not `as`: a cast would truncate on
    // a 32-bit target and wrap the sign here.
    use std::convert::TryFrom as _;
    match __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.get(usize::try_from(i).unwrap_or(usize::MAX)) {
        Some(n) => i64::from(*n),
        None => 0,
    }
}
/// [`__sh_ps_at`] in the store's word currency, for the readers that hand a
/// `Word` on (`${PIPESTATUS[0]}` in a word list).
fn __sh_ps_word(i: i64) -> Word {
    Word::Owned(__sh_ps_at(i).to_string())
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
    {
        let __oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
        __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = std::fs::File::create("noexec.sh").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["#!/bin/sh\necho hi\n"]], false);
        __SH_CELLS.rc.store(0, Ordering::SeqCst);
        __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __oldout);
    }
    __SH_CELLS.rc.store(__sh_run_argv(&["nosuch_xyz"], 9), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("lone-missing rc={} ps={} ps0={}", __SH_CELLS.rc.load(Ordering::SeqCst), __sh_ps_words().join(" "), __sh_ps_word(0)).into()]], true);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    __SH_CELLS.rc.store(__sh_pipe(&[&["nosuch_xyz"], &["cat"]], None, None, 11), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("pipe-missing rc={} ps={} ps0={}", __SH_CELLS.rc.load(Ordering::SeqCst), __sh_ps_words().join(" "), __sh_ps_word(0)).into()]], true);
    __SH_CELLS.rc.store(__sh_run_argv(&["./noexec.sh"], 13), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("lone-noexec rc={} ps={} ps0={}", __SH_CELLS.rc.load(Ordering::SeqCst), __sh_ps_words().join(" "), __sh_ps_word(0)).into()]], true);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    __SH_CELLS.rc.store(__sh_pipe(&[&["./noexec.sh"], &["cat"]], None, None, 15), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("pipe-noexec rc={} ps={} ps0={}", __SH_CELLS.rc.load(Ordering::SeqCst), __sh_ps_words().join(" "), __sh_ps_word(0)).into()]], true);
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
}