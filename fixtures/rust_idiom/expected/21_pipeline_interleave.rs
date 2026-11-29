use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;

static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }

thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false }) }; }

static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_q(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    o.push('\'');
    for c in s.chars() {
        if c == '\'' { o.push_str("'\\''"); } else { o.push(c); }
    }
    o.push('\'');
    o
}

fn __sh_wq(ws: &[Word]) -> String {
    let mut o = String::new();
    for (i, w) in ws.iter().enumerate() {
        if i > 0 { o.push(' '); }
        o.push('\'');
        for c in w.chars() {
            if c == '\'' { o.push_str("'\\''"); } else { o.push(c); }
        }
        o.push('\'');
    }
    o
}

fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool) {
    // no echo in this program used -e: there is no unescape arm and no
    // `__sh_echo_esc` dependency, and no argument to pass for one.
    // a word's `$((â¦))` arith expansion FAILED (an empty positional
    // makes the expanded text a syntax error) â bash suppresses the
    // WHOLE simple command, not just the word
    if __SH_ARITH_WORD_FAIL.swap(false, Ordering::SeqCst) { return; }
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

fn __sh_spawn(cmd: &str, input: Option<&[u8]>) -> i32 {
    // a shell-out inside a native stage inherits the stage's stdin
    // (`echo x | grep -f <(â¦)` â the grep reads the echo's buffer)
    let mut input = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.clone();
    if input.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            input = Some(d);
        }
    }
    let want_out = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some() || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    if !want_out {
        // the child inherits fd 1 raw â flush Rust's buffered stdout
        // first so prints BEFORE the child hit the pipe first
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if input.is_none() {
        if let Some(p) = &stdin_path {
            // the child must see the REAL device fd (`tty < /dev/pts/5`
            // needs isatty, which a byte pipe lacks)
            if let Ok(f) = std::fs::File::open(p) {
                c.stdin(std::process::Stdio::from(f));
            }
        }
    }
    if input.is_some() { c.stdin(std::process::Stdio::piped()); }
    let Ok(mut ch) = c.spawn() else { return 1 };
    if let Some(data) = input {
        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
    }
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    let rc = ch.wait().map_or(1, |s| s.code().unwrap_or(1));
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

fn __sh_pipe<W: AsRef<str>>(stages: &[&[W]], input: Option<&[u8]>, sink: Option<&mut Vec<u8>>) -> i32 {
    // The emitted program owns the pipeline: every stage is spawned right
    // here and the stages are connected with REAL OS pipes, so nothing is
    // handed back to `bash -c`. SIGPIPE works because the kernel closes the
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
    let mut children: Vec<std::process::Child> = Vec::new();
    let mut spawn_err = false;
    for (i, argv) in stages.iter().enumerate() {
        let Some(prog) = argv.first() else { spawn_err = true; break; };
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
        }
        if i < last || sink.is_some() || want_out { c.stdout(std::process::Stdio::piped()); }
        let Ok(mut ch) = c.spawn() else { spawn_err = true; break; };
        if i == 0 {
            if let Some(data) = input.take() {
                if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
            }
        }
        if i < last { prev = ch.stdout.take(); }
        children.push(ch);
    }
    let mut out = Vec::new();
    if sink.is_some() || want_out {
        // read the tail BEFORE waiting: a stage that keeps writing would
        // block on a full pipe otherwise
        if let Some(mut so) = children.last_mut().and_then(|c| c.stdout.take()) {
            let _ = std::io::Read::read_to_end(&mut so, &mut out);
        }
    }
    // bash gives PIPESTATUS one entry per stage; the last stage's status is
    // the pipeline's `$?`
    let mut statuses: Vec<i32> = Vec::new();
    for ch in &mut children {
        statuses.push(ch.wait().map_or(1, |s| s.code().unwrap_or(1)));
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
    if spawn_err { return 1; }
    statuses.last().copied().unwrap_or(0)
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
fn main() {
    __sh_print_words(&[&["start:"]], false);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["cat".into(), "alpha.txt".into()].as_slice(), vec!["tr".into(), "a-z".into(), "A-Z".into()].as_slice(), vec!["wc".into(), "-l".into()].as_slice()], None, None), Ordering::SeqCst);
    __sh_print_words(&[&["flush:"]], false);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf1: Vec<u8> = Vec::new();
    {
    let __sh_oldout2 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["one\ntwo\nthree\n"]], false);
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf1 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout2);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["sort".into(), "-r".into()].as_slice(), vec!["head".into(), "-2".into()].as_slice()], Some(&__sh_pbuf1), None), Ordering::SeqCst);
    __sh_print_words(&[&["glob:"]], false);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["wc".into(), "-l".into(), "alpha.txt".into(), "beta.txt".into(), "gamma.txt".into()].as_slice(), vec!["grep".into(), "total".into()].as_slice()], None, None), Ordering::SeqCst);
    __sh_v_set_s("two", {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf6: Vec<u8> = Vec::new();
    {
    let __sh_oldout7 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["a\nb\nc\n"]], false);
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf6 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout7);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["sed".into(), "-n".into(), "2p".into()].as_slice()], Some(&__sh_pbuf6), None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
});
    __sh_print_words::<Word>(&[&[format!("two={}", __sh_v_s("two")).into()]], true);
    __sh_print_words::<Word>(&[&[format!("head:{}", {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf8: Vec<u8> = Vec::new();
    {
    let __sh_oldout9 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["x\ny\nz\n"]], false);
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf8 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout9);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["tail".into(), "-1".into()].as_slice()], Some(&__sh_pbuf8), None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
}).into()]], true);
    let lastcats = {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["cat".into(), "alpha.txt".into(), "beta.txt".into()].as_slice(), vec!["wc".into(), "-l".into()].as_slice()], None, None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
};
    __sh_print_words::<Word>(&[&[format!("lines={lastcats}").into()]], true);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let __sh_pbuf11: Vec<u8> = Vec::new();
    let __sh_stg12: String = format!("{} > {}", __sh_wq(&["grep".into(), "-h".into(), ".".into(), "alpha.txt".into(), "beta.txt".into()]), __sh_q("joined.txt"));
    let __sh_stg13: String = __sh_wq(&["wc".into(), "-c".into()]);
    let __sh_stg14: String = format!("{__sh_stg12} | {__sh_stg13}");
    __SH_RC.store(__sh_spawn(&__sh_stg14, Some(&__sh_pbuf11)), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
    __SH_RC.store(__sh_spawn(&format!("{} < {}", __sh_wq(&["wc".into(), "-l".into()]), __sh_q("joined.txt")), None), Ordering::SeqCst);
    __sh_print_words(&[&["end\n"]], false);
    __sh_v_set_s("PRINTF_NUM", "42");
    __sh_print_words::<Word>(&[&[format!("pn={}", __sh_v_s("PRINTF_NUM")).into()]], true);
    __SH_RC.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}