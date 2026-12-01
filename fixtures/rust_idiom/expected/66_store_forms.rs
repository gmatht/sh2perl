use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;


thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false }) }; }

fn __sh_local_guard(names: &'static [&'static str]) -> __ShLocalGuard {
    __ShLocalGuard::new(names)
}
struct __ShLocalGuard { saved: Vec<(&'static str, Option<__ShVar>)> }
impl __ShLocalGuard {
    fn new(names: &'static [&'static str]) -> Self {
        let got: Vec<Option<__ShVar>> = __SH_VARS.with(|s| {
            let mut st = s.borrow_mut();
            names.iter().map(|n| st.vars.remove(*n)).collect()
        });
        Self { saved: names.iter().copied().zip(got).collect() }
    }
}
impl Drop for __ShLocalGuard {
    fn drop(&mut self) {
        let mut gone = Vec::new();
        let mut back = Vec::new();
        for (n, v) in self.saved.drain(..) {
            match v {
                Some(v) => back.push((n, v)),
                None => gone.push(n),
            }
        }
        for (n, v) in back {
            __sh_v_restore_one(n, Some(v));
        }
        for n in gone {
            __sh_v_restore_one(n, None);
        }
    }
}

fn __sh_run_argv<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let Some(prog) = argv.first() else { return 0; };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    // the child inherits fd 1 raw â flush Rust's buffered stdout first so a
    // `print!` written before it reaches fd 1 ahead of the child's bytes
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let rc = match c.spawn() {
        Ok(mut ch) => ch.wait().map_or(1, __sh_status),
        Err(e) => __sh_spawn_status(prog.as_ref(), &e, line),
    };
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

fn __sh_v_w(name: &str) -> Vec<Word> {
    match __sh_v_get(name) {
        Some(v) => {
            if let Some(w) = v.val.words { return w; }
            if let Some(n) = v.val.ints {
                return n.iter().map(|i| Word::Owned(i.to_string())).collect();
            }
            if let Some(m) = v.val.assoc {
                return m.values().map(|x| Word::Owned(x.clone())).collect();
            }
            vec![Word::Owned(v.val.text().into_owned())]
        }
        None => Vec::new(),
    }
}
fn __sh_v_set_w(name: &str, v: Vec<Word>) {
    __sh_v_put(name, __ShVal { words: Some(v), ..__ShVal::default() });
}
/// One indexed element (`${a[i]}`): the caller has already applied bash's
/// bounds rule, so an out-of-range read is the empty word, never a panic.
fn __sh_v_w_at(name: &str, i: usize) -> Word {
    __sh_v_w(name).into_iter().nth(i).unwrap_or_else(|| Word::Owned(String::new()))
}
fn __sh_vw_w<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<Vec<Word>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_w(name));
    let r = f(&tmp);
    __sh_v_set_w(name, tmp.into_inner());
    r
}

/// `${#name}`: text length for a scalar, element count for an array or map.
fn __sh_v_len(name: &str) -> i64 { use std::convert::TryFrom as _;
    match __sh_v_get(name) {
        Some(v) => {
            if let Some(w) = &v.val.words { return i64::try_from(w.len()).unwrap_or(i64::MAX); }
            if let Some(n) = &v.val.ints { return i64::try_from(n.len()).unwrap_or(i64::MAX); }
            if let Some(m) = &v.val.assoc { return i64::try_from(m.len()).unwrap_or(i64::MAX); }
            i64::try_from(v.val.text().chars().count()).unwrap_or(i64::MAX)
        }
        None => 0,
    }
}


/// Every piece of shell runtime state, behind ONE lock. The fields are
/// exactly the ones this program uses: an unused field would be dead code.
struct __ShState {
    pipestatus: Vec<i32>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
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
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
};
fn main() {
    __sh_v_set_s("n", "outer");
    touch_n();
    println!("{}", shadowme());
    touch_n();
    println!("n={}", __sh_v_s("n"));
    __sh_v_set_s("exported", "env-value");
    __sh_v_export("exported");
    __sh_v_set_s("exported", "store-value");
    __SH_CELLS.rc.store(__sh_run_argv::<Word>(&["bash".into(), "-c".into(), "echo \"child=$exported\"".into()], 28), Ordering::SeqCst);
    __sh_v_set_w("arr", vec!["a".into(), "b".into()]);
    { let __val = "B"; __sh_vw_w("arr", |v| { let mut b = v.borrow_mut(); let i: usize = 1; if b.len() <= i { b.resize(i + 1, Word::Borrowed("")); } b[i] = __val.into(); }); }
    println!("arr={}/{}/{}", { let __k = 0; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_w_at("arr", __i) }, { let __k = 1; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_w_at("arr", __i) }, (__sh_v_len("arr")));
}

fn shadowme() -> String {
    let __sh_local1 = __sh_local_guard(&["n"]);
    __sh_v_set_s("n", "inner");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    format!("shadow={}", __sh_v_s("n"))
}

fn touch_n() {
    __sh_v_set_s("n", format!("{}+fn", __sh_v_s("n")));
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}