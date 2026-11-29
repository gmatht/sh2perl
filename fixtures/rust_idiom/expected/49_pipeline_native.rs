use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;

static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }


static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

fn __sh_pipe<W: AsRef<str>>(stages: &[&[W]], input: Option<&[u8]>, sink: Option<&mut Vec<u8>>) -> i32 {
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

fn __sh_stage(argv: &[Word], input: Option<&[u8]>, in_path: Option<&str>, out_path: Option<&str>, append: bool) -> i32 {
    let Some(prog) = argv.first() else { return 1; };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    if let Some(p) = in_path {
        if let Ok(f) = std::fs::File::open(p) { c.stdin(std::process::Stdio::from(f)); }
    } else if input.is_some() {
        c.stdin(std::process::Stdio::piped());
    }
    if let Some(p) = out_path {
        let f = if append {
            std::fs::OpenOptions::new().append(true).create(true).open(p)
        } else {
            std::fs::File::create(p)
        };
        if let Ok(f) = f { c.stdout(std::process::Stdio::from(f)); }
    } else {
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    let Ok(mut ch) = c.spawn() else { return 1; };
    if in_path.is_none() {
        if let Some(d) = input {
            if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, d); }
        }
    }
    ch.wait().map_or(1, |s| s.code().unwrap_or(1))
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
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf0: Vec<u8> = Vec::new();
    {
    let __sh_oldout1 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["b\na\nc\n"]], false);
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf0 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout1);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["sort".into()].as_slice()], Some(&__sh_pbuf0), None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf2: Vec<u8> = Vec::new();
    {
    let __sh_oldout3 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["x\ny\nz\n"]], false);
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf2 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout3);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["head".into(), "-1".into()].as_slice(), vec!["tr".into(), "x".into(), "X".into()].as_slice()], Some(&__sh_pbuf2), None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf4: Vec<u8> = Vec::new();
    {
    let __sh_oldout5 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["one\ntwo\n"]], false);
    __sh_pbuf4 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout5);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["grep".into(), "one".into()].as_slice()], Some(&__sh_pbuf4), None), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf6: Vec<u8> = Vec::new();
    {
    let __sh_oldout7 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_print_words(&[&["a\n"]], false);
    __sh_pbuf6 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout7);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["grep".into(), "zzz".into()].as_slice()], Some(&__sh_pbuf6), None), Ordering::SeqCst);
    __sh_print_words::<Word>(&[&[format!("fail-rc={}", __SH_RC.load(Ordering::SeqCst)).into()]], true);
    {
        let __oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
        __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = std::fs::File::create("pipe_in.txt").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["k\n"]], false);
        __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __oldout);
    }
    __SH_RC.store(__sh_stage(&["wc".into(), "-l".into()], None, Some("pipe_in.txt"), None, false), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf8: Vec<u8> = Vec::new();
    __SH_RC.store(__sh_stage(&["grep".into(), "-h".into(), ".".into(), "pipe_in.txt".into()], None, None, Some("pipe_out.txt"), false), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
    __sh_pbuf8.clear();
    __SH_RC.store(__sh_pipe::<Word>(&[vec!["wc".into(), "-c".into()].as_slice()], Some(&__sh_pbuf8), None), Ordering::SeqCst);
    __SH_RC.store(__sh_stage(&["wc".into(), "-l".into()], None, Some("pipe_out.txt"), None, false), Ordering::SeqCst);
    std::process::exit(__SH_RC.load(Ordering::SeqCst));
}