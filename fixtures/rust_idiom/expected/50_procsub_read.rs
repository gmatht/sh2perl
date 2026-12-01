use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;




thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new() }); }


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

fn __sh_ps_fifo() -> String {
    // UNIQUE per call: two process substitutions in one program must never
    // share a path (the second would unlink the first), and two programs
    // running at once must not collide either.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir();
    let mut n: u32 = 0;
    loop {
        let p = base.join(format!("sh2_ps_{}_{}_{}", std::process::id(), stamp, n));
        // a child that inherits fd 1 must not overtake buffered stdout
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let ok = std::process::Command::new("mkfifo")
            .arg(&p)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok { return p.to_string_lossy().into_owned(); }
        n += 1;
        if n > 100 { return p.to_string_lossy().into_owned(); }
    }
}
fn __sh_ps_spawn<W: AsRef<str>>(argv: &[W], stdin_path: Option<&str>) -> Result<std::process::Child, i32> {
    let Some(prog) = argv.first() else { return Err(1); };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    let want_out = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some()
        || __SH_VARS.with(|v| v.borrow().outfile.borrow().is_some());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if let Some(p) = stdin_path {
        let f = std::fs::File::open(p).map_err(|_| 1)?;
        c.stdin(std::process::Stdio::from(f));
    }
    // A consumer that never started is a STATUS, not an empty `Option`: the
    // caller reports 127/126 exactly as a plain command would.
    c.spawn().map_err(|e| __sh_spawn_status(prog.as_ref(), &e, 0))
}
fn __sh_ps_wait(ch: Result<std::process::Child, i32>) -> i32 {
    let Ok(mut ch) = ch else { return ch.err().unwrap_or(1); };
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() { let _ = std::io::Read::read_to_end(&mut so, &mut out); }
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
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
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
    let __sh_ps_path0 = __sh_ps_fifo();
    __sh_v_set_s("__ps_tmp0", __sh_ps_path0);
    let __sh_ps_path0 = __sh_v_s("__ps_tmp0");
    let __sh_ps_child = __sh_ps_spawn::<Word>(&["cat".into(), __sh_v_s("__ps_tmp0").into()], None);
    let mut __sh_ps_joins1 = Vec::new();
    if __sh_ps_child.is_ok() {
        __sh_ps_joins1.push(std::thread::spawn(move || {     let __sh_ps_oldout2 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().write(true).open(__sh_ps_path0.as_str()).ok());
    __sh_print_words(&[&["a\nb\n"]], false);
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_ps_oldout2);
 }));
    }
    for __sh_ps_join in __sh_ps_joins1 { let _ = __sh_ps_join.join(); }
    __SH_CELLS.rc.store(__sh_ps_wait(__sh_ps_child), Ordering::SeqCst);
    let _ = std::fs::remove_file(__sh_v_s("__ps_tmp0"));
    let __sh_ps_path4 = __sh_ps_fifo();
    __sh_v_set_s("__ps_tmp1", __sh_ps_path4);
    let __sh_ps_path4 = __sh_v_s("__ps_tmp1");
    let __sh_ps_path5 = __sh_ps_fifo();
    __sh_v_set_s("__ps_tmp2", __sh_ps_path5);
    let __sh_ps_path5 = __sh_v_s("__ps_tmp2");
    let __sh_ps_child = __sh_ps_spawn::<Word>(&["diff".into(), __sh_v_s("__ps_tmp1").into(), __sh_v_s("__ps_tmp2").into()], None);
    let mut __sh_ps_joins6 = Vec::new();
    if __sh_ps_child.is_ok() {
        __sh_ps_joins6.push(std::thread::spawn(move || {     let __sh_ps_oldout7 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().write(true).open(__sh_ps_path4.as_str()).ok());
    __sh_print_words(&[&["a\n"]], false);
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_ps_oldout7);
 }));
        __sh_ps_joins6.push(std::thread::spawn(move || {     let __sh_ps_oldout9 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().write(true).open(__sh_ps_path5.as_str()).ok());
    __sh_print_words(&[&["b\n"]], false);
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_ps_oldout9);
 }));
    }
    for __sh_ps_join in __sh_ps_joins6 { let _ = __sh_ps_join.join(); }
    __SH_CELLS.rc.store(__sh_ps_wait(__sh_ps_child), Ordering::SeqCst);
    let _ = std::fs::remove_file(__sh_v_s("__ps_tmp1"));
    let _ = std::fs::remove_file(__sh_v_s("__ps_tmp2"));
    __sh_print_words::<Word>(&[&[format!("diff-rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]], true);
    let __sh_ps_path11 = __sh_ps_fifo();
    __sh_v_set_s("__ps_tmp3", __sh_ps_path11);
    let __sh_ps_path11 = __sh_v_s("__ps_tmp3");
    let __sh_ps_child = __sh_ps_spawn::<Word>(&["cat".into(), __sh_v_s("__ps_tmp3").into()], None);
    let mut __sh_ps_joins12 = Vec::new();
    if __sh_ps_child.is_ok() {
        __sh_ps_joins12.push(std::thread::spawn(move || {     let __sh_ps_oldout13 = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().write(true).open(__sh_ps_path11.as_str()).ok());
    __sh_print_words(&[&["x\ny\n"]], false);
    __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __sh_ps_oldout13);
 }));
    }
    for __sh_ps_join in __sh_ps_joins12 { let _ = __sh_ps_join.join(); }
    __SH_CELLS.rc.store(__sh_ps_wait(__sh_ps_child), Ordering::SeqCst);
    let _ = std::fs::remove_file(__sh_v_s("__ps_tmp3"));
    std::process::exit(__SH_CELLS.rc.load(Ordering::SeqCst));
}