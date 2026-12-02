use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;



thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new(), ro_trip: false, unwind: false, at_line: 0 }); }


fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]]) {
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
    s.push('\n');
    let mut used = false;
    __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

fn __sh_puts(s: &str) {
    // constant-echo path for a program that DOES use a redirect/capture
    // sink: the caller has already joined the words and applied -n/-e,
    // so this only routes to the active sink before stdout. (A
    // runtime-free program emits a bare print! instead and never calls
    // this.)
    let mut used = false;
    __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

/// The `[ -n WORD ]` / `[ WORD ]` test as a named predicate: spelled
/// `!word.is_empty()` inline it makes every `if`/`else` over it a
/// `clippy::if_not_else` finding, and the negation is the test, not a typo.
fn __sh_nonempty(s: &str) -> bool { !s.is_empty() }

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

fn __sh_arg(i: usize) -> String {
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.get(i).cloned().unwrap_or_default()
}

fn __sh_trap_fn(f: impl FnMut() + Send + 'static) {
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).traps.push(Box::new(f));
}

fn __sh_run_traps() {
    let mut hs = std::mem::take(&mut __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).traps);
    // a lowered handler runs IN this shell: it reads and writes the same
    // store, exactly where bash runs the trap
    for h in &mut hs {
        h();
    }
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
    readonly: bool,
}
impl __ShVar {
    fn empty() -> __ShVar {
        __ShVar { val: __ShVal::default(), exported: false, readonly: false }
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
    /// set by a REFUSED ASSIGNMENT: bash answers one by unwinding every
    /// enclosing compound command back to the top level (the shell keeps
    /// running, the statement's status is 1). Cleared at the top level, so a
    /// refused `unset` â which bash fails without unwinding â never sets it.
    unwind: bool,
    /// source line of the statement being executed (`__sh_v_at`), which is
    /// what bash prefixes a refused write's diagnostic with
    at_line: u32,
}
fn __sh_v_get(name: &str) -> Option<__ShVar> {
    __SH_VARS.with(|s| s.borrow().vars.get(name).cloned())
}

/// Write one value through the store. A readonly name keeps its value and
/// fails the way bash fails (`<name>: readonly variable`, status 1); an
/// exported name re-syncs the process environment so children inherit the
/// new value.
fn __sh_v_save(name: &str) -> Option<__ShVar> {
    __sh_v_get(name)
}
fn __sh_v_restore_one(name: &str, saved: Option<__ShVar>) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        match saved {
            Some(v) => { s.vars.insert(name.to_string(), v); }
            None => { s.vars.remove(name); }
        }
    });
}

/// `export NAME` â the flag lives in the store, so every later write keeps
/// the child environment in sync.
fn __sh_v_export(name: &str) {
    let mut val = None;
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty);
        e.exported = true;
        val = Some(e.val.text().into_owned());
    });
    if let Some(v) = val { std::env::set_var(name, v); }
}

fn __sh_v_put(name: &str, val: __ShVal) {
    let mut denied = false;
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        let st = &mut *s;
        let e = st.vars.entry(name.to_string()).or_insert_with(__ShVar::empty);
        if e.readonly {
            st.ro_trip = true;
            st.unwind = true;
            denied = true;
            return;
        }
        e.val = val;
        if e.exported {
            let t = e.val.text();
            std::env::set_var(name, t.as_ref());
        }
    });
    if denied {
        eprintln!("{}: {}: readonly variable", __sh_v_where(), name);
        __SH_CELLS.rc.store(1, Ordering::SeqCst);
    }
}

/// `unset NAME` â a readonly name keeps its entry and fails like bash.
fn __sh_v_unset(name: &str) {
    let mut denied = false;
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        let st = &mut *s;
        match st.vars.get(name) {
            Some(e) if e.readonly => {
                st.ro_trip = true;
                denied = true;
            }
            Some(_) => { st.vars.remove(name); }
            None => {}
        }
    });
    if denied {
        eprintln!(
            "{}: unset: {}: cannot unset: readonly variable",
            __sh_v_where(),
            name
        );
        __SH_CELLS.rc.store(1, Ordering::SeqCst);
    }
}

fn __sh_v_rc_trip() -> bool {
    __SH_VARS.with(|s| std::mem::replace(&mut s.borrow_mut().ro_trip, false))
}

/// A refused assignment unwinds the enclosing compound commands: the body it
/// happened in, then every body around it, up to the top-level statement list.
/// Each emitted body asks this at the end of every statement and leaves itself
/// when it is set; the top level clears it, so the shell carries on with the
/// refused assignment's status â exactly what bash does.
fn __sh_v_unwind_pending() -> bool {
    __SH_VARS.with(|s| s.borrow().unwind)
}
fn __sh_v_unwind_clear() {
    __SH_VARS.with(|s| s.borrow_mut().unwind = false);
}
/// Re-arm the status trip as the function returns to its caller: bash's
/// function ended on the refused assignment, so the CALL's status is 1 and
/// the caller's own status write reads it from here.
fn __sh_v_unwind_trip() {
    __SH_VARS.with(|s| s.borrow_mut().ro_trip = true);
}

/// The diagnostic prefix a shell diagnostic carries: bash prints `$0`, and
/// the emitted program's `$0` is its own argv[0].
fn __sh_prog() -> String {
    std::env::args().next().unwrap_or_default()
}
/// Record the source line of the statement whose store write can be refused
/// (`readonly`). Bash's message is `<prog>: line N: <name>: â¦`; the renderer
/// knows N and hands it here, so no accessor formats a location itself.
fn __sh_v_at(line: u32) {
    __SH_VARS.with(|s| s.borrow_mut().at_line = line);
}
fn __sh_v_where() -> String {
    let line = __SH_VARS.with(|s| s.borrow().at_line);
    if line == 0 {
        // no source line in the IR for this statement: print the bare prefix
        // rather than a wrong one (a nested statement in the current markup)
        __sh_prog()
    } else {
        format!("{}: line {}", __sh_prog(), line)
    }
}

fn __sh_v_mark_readonly(name: &str) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty).readonly = true;
    });
}

fn __sh_v_fork() -> __ShStore {
    __SH_VARS.with(|s| s.borrow().clone())
}
fn __sh_v_restore(sv: __ShStore) {
    __SH_VARS.with(|s| *s.borrow_mut() = sv);
}

fn __sh_v_set_i(name: &str, v: i64) {
    __sh_v_put(name, __ShVal { int: Some(v), ..__ShVal::default() });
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
    argv: Vec<String>,
    out: Option<Vec<u8>>,
    stdin: Option<Box<dyn std::io::Read + Send>>,
    stdin_path: Option<std::path::PathBuf>,
    pipestatus: Vec<i32>,
    traps: Vec<Box<dyn FnMut() + Send>>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    argv: Vec::new(),
    out: None,
    stdin: None,
    stdin_path: None,
    pipestatus: Vec::new(),
    traps: Vec::new(),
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
    __sh_v_unwind_clear();
    __sh_v_set_s("GREETING", "hello");
    __sh_v_export("GREETING");
    __sh_v_unwind_clear();
    __sh_v_set_s("GREETING", format!("{} world", __sh_v_s("GREETING")));
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("greeting={}", __sh_v_s("GREETING")).into()]]);
    __sh_v_unwind_clear();
    __SH_CELLS.rc.store(__sh_run_argv::<Word>(&["bash".into(), "-c".into(), "echo \"child=$GREETING\"".into()], 12), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_v_set_s("LIMIT", "3");
    __sh_v_mark_readonly("LIMIT");
    __sh_v_unwind_clear();
    __sh_v_at(15);
    __sh_v_set_s("LIMIT", "9");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("limit={} rc={}", __sh_v_s("LIMIT"), __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(17);
    __sh_v_unset("LIMIT");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-ro={} rc={}", __sh_v_s("LIMIT"), __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(20);
    __sh_v_unset("GREETING");
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset=[{}]", __sh_v_s("GREETING")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(23);
    __sh_v_set_s("n", "5");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_v_unwind_clear();
    let __shv_w: Vec<Vec<Word>> = vec![vec![grow().into()]];
    let __shv_p: Vec<&[Word]> = __shv_w.iter().map(std::vec::Vec::as_slice).collect();
    if !__sh_v_unwind_pending() { __sh_print_words(&__shv_p); }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("afterfn={}", __sh_v_s("n")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(31);
    let __sh_sv0 = __sh_v_save("n");
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(31);
        __sh_v_set_s("n", "11");
        if __sh_v_unwind_pending() { break 'unwind; }
        __sh_print_words::<Word>(&[&[format!("sub={}", __sh_v_s("n")).into()]]);
    }
    __sh_v_restore_one("n", __sh_sv0);
    if __sh_v_unwind_pending() { __SH_CELLS.rc.store(1, Ordering::SeqCst); __sh_v_unwind_clear(); }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("aftersub={}", __sh_v_s("n")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(34);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf1: Vec<u8> = Vec::new();
    {
let __sh_vsnap3 = __sh_v_fork();
    let __sh_oldout2 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
        __sh_puts("alpha\n");
        __SH_CELLS.rc.store(0, Ordering::SeqCst);
    }
    __sh_pbuf1 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_oldout2);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_CELLS.rc.load(Ordering::SeqCst));
__sh_v_restore(__sh_vsnap3);
}
    {
let __sh_vsnap6 = __sh_v_fork();
    let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(Box::new(std::io::Cursor::new(__sh_pbuf1)));
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
        let mut __sh_while_ran4 = false;
        let mut __sh_while_last5 = 0;
        while {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, &__sh_ifs(), 1);
__sh_v_set_s("w", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
} {
            __sh_while_ran4 = true;
            'unwind1: {
                if __sh_v_unwind_pending() { break 'unwind1; }
                __sh_print_words::<Word>(&[&[format!("pipe={} n={}", __sh_v_s("w"), __sh_v_s("n")).into()]]);
                __SH_CELLS.rc.store(0, Ordering::SeqCst);
            }
            __sh_while_last5 = __SH_CELLS.rc.load(Ordering::SeqCst);
            if __sh_v_unwind_pending() { break; }
        }
        if __sh_while_ran4 { __SH_CELLS.rc.store(__sh_while_last5, Ordering::SeqCst); } else { __SH_CELLS.rc.store(0, Ordering::SeqCst); }
    }
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_CELLS.rc.load(Ordering::SeqCst));
__sh_v_restore(__sh_vsnap6);
}
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("after={}", __sh_v_s("n")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(44);
    __sh_v_set_s("LIMIT", "31");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-top rc={} after={}", __SH_CELLS.rc.load(Ordering::SeqCst), __sh_v_s("LIMIT")).into()]]);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_v_unwind_clear();
    refuse_fn();
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-fn rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(55);
    if __sh_nonempty(&format!("{}x", __sh_v_s("LIMIT"))) {
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(56);
            __sh_v_set_s("LIMIT", "33");
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            if __sh_v_unwind_pending() { break 'unwind; }
            __sh_print_words(&[&["if-after-refusal"]]);
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        }
    } else {
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-if rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(61);
    for __sh_w7 in ["a", "b"] {
        __sh_v_set_s("i", __sh_w7.to_string());
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(62);
            __sh_v_set_s("LIMIT", "34");
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            if __sh_v_unwind_pending() { break 'unwind; }
            __sh_print_words(&[&["for-after-refusal"]]);
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        }
        if __sh_v_unwind_pending() { break; }
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-for rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(67);
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(Box::new(std::io::Cursor::new(Vec::from("line1\nline2\n"))));
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
            let mut __sh_while_ran8 = false;
            let mut __sh_while_last9 = 0;
            while {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, &__sh_ifs(), 1);
__sh_v_set_s("w", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
} {
                __sh_while_ran8 = true;
                'unwind1: {
                    if __sh_v_unwind_pending() { break 'unwind1; }
    __sh_v_at(68);
                    __sh_v_set_s("LIMIT", "35");
                    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
                    if __sh_v_unwind_pending() { break 'unwind1; }
                    __sh_print_words(&[&["while-after-refusal"]]);
                    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
                }
                __sh_while_last9 = __SH_CELLS.rc.load(Ordering::SeqCst);
                if __sh_v_unwind_pending() { break; }
            }
            if __sh_while_ran8 { __SH_CELLS.rc.store(__sh_while_last9, Ordering::SeqCst); } else { __SH_CELLS.rc.store(0, Ordering::SeqCst); }
        }
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-while rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(76);
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(76);
        __sh_v_set_s("LIMIT", "36");
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        if __sh_v_unwind_pending() { break 'unwind; }
        __sh_print_words(&[&["block-after-refusal"]]);
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-block rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(79);
    let __sh_sv10 = __sh_v_save("LIMIT");
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(79);
        __sh_v_set_s("LIMIT", "37");
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        if __sh_v_unwind_pending() { break 'unwind; }
        __sh_puts("sub-after-refusal\n");
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    __sh_v_restore_one("LIMIT", __sh_sv10);
    if __sh_v_unwind_pending() { __SH_CELLS.rc.store(1, Ordering::SeqCst); __sh_v_unwind_clear(); }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("refuse-sub rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_v_unwind_clear();
    unset_refuse_fn();
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-fn rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(89);
    if __sh_nonempty(&format!("{}x", __sh_v_s("LIMIT"))) {
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(90);
            __sh_v_unset("LIMIT");
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            if __sh_v_unwind_pending() { break 'unwind; }
            __sh_print_words::<Word>(&[&[format!("unset-if-after rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        }
    } else {
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-if rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(95);
    for __sh_w11 in ["a", "b"] {
        __sh_v_set_s("i", __sh_w11.to_string());
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(96);
            __sh_v_unset("LIMIT");
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            if __sh_v_unwind_pending() { break 'unwind; }
            __sh_print_words::<Word>(&[&[format!("unset-for-after rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
            __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        }
        if __sh_v_unwind_pending() { break; }
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-for rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(101);
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(Box::new(std::io::Cursor::new(Vec::from("line1\nline2\n"))));
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
            let mut __sh_while_ran12 = false;
            let mut __sh_while_last13 = 0;
            while {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, &__sh_ifs(), 1);
__sh_v_set_s("w", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
} {
                __sh_while_ran12 = true;
                'unwind1: {
                    if __sh_v_unwind_pending() { break 'unwind1; }
    __sh_v_at(102);
                    __sh_v_unset("LIMIT");
                    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
                    if __sh_v_unwind_pending() { break 'unwind1; }
                    __sh_print_words::<Word>(&[&[format!("unset-while-after rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
                    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
                }
                __sh_while_last13 = __SH_CELLS.rc.load(Ordering::SeqCst);
                if __sh_v_unwind_pending() { break; }
            }
            if __sh_while_ran12 { __SH_CELLS.rc.store(__sh_while_last13, Ordering::SeqCst); } else { __SH_CELLS.rc.store(0, Ordering::SeqCst); }
        }
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
    }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-while rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_v_at(110);
    let __sh_sv14 = __sh_v_save("LIMIT");
    'unwind: {
        if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(110);
        __sh_v_unset("LIMIT");
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
        if __sh_v_unwind_pending() { break 'unwind; }
        __sh_print_words::<Word>(&[&[format!("unset-sub-after rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    __sh_v_restore_one("LIMIT", __sh_sv14);
    if __sh_v_unwind_pending() { __SH_CELLS.rc.store(1, Ordering::SeqCst); __sh_v_unwind_clear(); }
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("unset-sub rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]]);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("limit={}", __sh_v_s("LIMIT")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(121);
    __sh_v_set_i("TRAPPED", 0);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    {
    fn __sh_trap15() {

    }
    __sh_trap_fn(__sh_trap15);
    }
    __sh_v_unwind_clear();
    __sh_v_at(124);
    { let __src = std::fs::read_to_string("/dev/null").unwrap_or_default(); for __line in __src.lines() { if let Some((__n, __val)) = __line.trim().split_once('=') { if __n == "GREETING" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("GREETING", __v.trim()); } else if __n == "LIMIT" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("LIMIT", __v.trim()); } else if __n == "NAMEREF_ALIAS" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("NAMEREF_ALIAS", __v.trim()); } else if __n == "NAMEREF_TARGET" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("NAMEREF_TARGET", __v.trim()); } else if __n == "POSARG" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("POSARG", __v.trim()); } else if __n == "TRAPPED" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_i("TRAPPED", __sh_atoi(__v)); } else if __n == "i" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("i", __v.trim()); } else if __n == "n" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("n", __v.trim()); } else if __n == "w" { let __v = __val.trim_matches(|c| c == '\'' || c == '\"'); __sh_v_set_s("w", __v.trim()); } else { std::env::set_var(__n, __val.trim()); } } } }
    __sh_v_unwind_clear();
    __sh_v_at(126);
    __sh_v_set_s("NAMEREF_TARGET", "1");
    __sh_v_unwind_clear();
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("alias={} target={}", __sh_v_s("NAMEREF_TARGET"), __sh_v_s("NAMEREF_TARGET")).into()]]);
    __sh_v_unwind_clear();
    __sh_v_at(130);
    __sh_v_set_s("POSARG", __sh_arg(0));
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __sh_v_unwind_clear();
    __sh_print_words::<Word>(&[&[format!("pos=[{}] argc={}", __sh_v_s("POSARG"), __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.len()).into()]]);
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    let __sh_final = __SH_CELLS.rc.load(Ordering::SeqCst);
    __sh_run_traps();
    std::process::exit(__sh_final);
}

fn grow() -> String {
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return String::new(); }
    __sh_v_at(25);
    __sh_v_set_s("n", "7");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return String::new(); }
    format!("infn={}", __sh_v_s("n"))
}

fn refuse_fn() {
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return; }
    __sh_v_at(48);
    __sh_v_set_s("LIMIT", "32");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return; }
    println!("fn-after-refusal");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return; }
    println!("fn-after-rc={}", __SH_CELLS.rc.load(Ordering::SeqCst));
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}

fn unset_refuse_fn() {
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return; }
    __sh_v_at(83);
    __sh_v_unset("LIMIT");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    if __sh_v_unwind_pending() { __sh_v_unwind_trip(); return; }
    println!("unset-fn-after rc={}", __SH_CELLS.rc.load(Ordering::SeqCst));
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}

/// bash's arithmetic coercion of a shell VALUE (base 0, like `strtol`):
/// surrounding blanks are ignored, an optional sign is honoured, `0x`/`0X`
/// selects hex, a leading `0` selects octal, everything else is decimal, and
/// a value that does not fit an `i64` WRAPS (bash is two's complement, not
/// saturating: `v=99999999999999999999` is 7766279631452241919). The empty
/// string is 0. Text bash would reject outright (`08`, `12abc`) is 0 here:
/// bash prints "value too great for base" and abandons the command, the one
/// divergence this helper keeps (it is the sibling of the division-by-zero
/// message, §13).
fn __sh_atoi(s: &str) -> i64 {
    let t = s.trim();
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (radix, digits) = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        (16u32, h)
    } else if body.len() > 1 && body.starts_with('0') {
        (8u32, &body[1..])
    } else {
        (10u32, body)
    };
    let mut acc: i64 = 0;
    let mut any = false;
    for c in digits.chars() {
        let Some(d) = c.to_digit(radix) else { return 0 };
        acc = acc.wrapping_mul(i64::from(radix)).wrapping_add(i64::from(d));
        any = true;
    }
    if !any {
        return 0;
    }
    if neg {
        acc.wrapping_neg()
    } else {
        acc
    }
}
