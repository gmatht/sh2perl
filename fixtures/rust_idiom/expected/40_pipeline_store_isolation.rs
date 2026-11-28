use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;

static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }

thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false, unwind: false, at_line: 0 }) }; }

static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]]) {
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
    s.push('\n');
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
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
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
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

fn __sh_read_fields(line: &str, ifs: &str, n: usize) -> Vec<Word> {
    if n <= 1 || ifs.is_empty() { return vec![Word::Owned(line.to_string())]; }
    let ws = ifs.chars().all(|c| c == ' ' || c == '\t' || c == '\n');
    let ch: Vec<char> = line.chars().collect();
    let is_sep = |c: char| ifs.contains(c);
    let mut fields: Vec<Word> = Vec::new();
    let mut i = 0;
    while i < ch.len() && is_sep(ch[i]) { i += 1; }
    while fields.len() < n - 1 && i < ch.len() {
        let start = i;
        while i < ch.len() && !is_sep(ch[i]) { i += 1; }
        fields.push(Word::Owned(ch[start..i].iter().collect()));
        if i >= ch.len() { break; }
        i += 1;
        if ws { while i < ch.len() && is_sep(ch[i]) { i += 1; } }
    }
    let rest: String = ch[i.min(ch.len())..].iter().collect();
    fields.push(Word::Owned(rest));
    fields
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

fn __sh_v_get(name: &str) -> Option<__ShVar> {
    __SH_VARS.with(|s| s.borrow().vars.get(name).cloned())
}

/// Write one value through the store. A readonly name keeps its value and
/// fails the way bash fails (`<name>: readonly variable`, status 1); an
/// exported name re-syncs the process environment so children inherit the
/// new value.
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
        __SH_RC.store(1, Ordering::SeqCst);
    }
}

/// Save one name's whole entry (value plus flags) for a scope that must put
/// it back afterwards â a subshell, a background capture, a dynamic scope.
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
        __SH_RC.store(1, Ordering::SeqCst);
    }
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

/// `readonly NAME` / `declare -r` â refusal happens on every later write.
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

fn __sh_v_i(name: &str) -> i64 {
    match __sh_v_get(name) {
        Some(v) => match v.val.int {
            Some(n) => n,
            None => v.val.text().trim().parse::<i64>().unwrap_or(0),
        },
        None => 0,
    }
}
fn __sh_v_set_i(name: &str, v: i64) {
    __sh_v_put(name, __ShVal { int: Some(v), ..__ShVal::default() });
}
/// In-place mutation of an int home: the store materializes the value, runs
/// the body, and writes it back through `__sh_v_put` (readonly/export apply).
fn __sh_vw_i<R>(name: &str, f: impl FnOnce(&std::cell::Cell<i64>) -> R) -> R {
    let tmp = std::cell::Cell::new(__sh_v_i(name));
    let r = f(&tmp);
    __sh_v_set_i(name, tmp.get());
    r
}

fn __sh_v_s(name: &str) -> String {
    match __sh_v_get(name) { Some(v) => v.val.text().into_owned(), None => String::new() }
}
fn __sh_v_set_s(name: &str, v: impl Into<String>) {
    __sh_v_put(name, __ShVal { s: v.into(), ..__ShVal::default() });
}
fn __sh_vw_s<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<String>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_s(name));
    let r = f(&tmp);
    __sh_v_set_s(name, tmp.into_inner());
    r
}


/// Every piece of shell runtime state, behind ONE lock. The fields are
/// exactly the ones this program uses: an unused field would be dead code.
struct __ShState {
    out: Option<Vec<u8>>,
    stdin: Option<Box<dyn std::io::Read + Send>>,
    pipestatus: Vec<i32>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
    stdin: None,
    pipestatus: Vec::new(),
});
fn main() {
    __sh_v_set_s("i", "1");
    __sh_v_export("i");
    __sh_v_set_i("j", 1);
    __SH_RC.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf0: Vec<u8> = Vec::new();
    {
    let __sh_oldout1 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_puts("x\n");
    __SH_RC.store(0, Ordering::SeqCst);
    __sh_pbuf0 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout1);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    {
let __sh_vsnap4 = __sh_v_fork();
    let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(Box::new(std::io::Cursor::new(__sh_pbuf0)));
    let mut __sh_while_ran2 = false;
    let mut __sh_while_last3 = 0;
    while {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("v", __f.first().cloned().unwrap_or_default());
__SH_RC.store(i32::from(!__any), Ordering::SeqCst);
__any
} {
        __sh_while_ran2 = true;
        __sh_v_set_s("i", { let __v = (__sh_add(__sh_v_i("i"), 1)).to_string(); if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) { String::new() } else { __v } });
        __sh_v_set_i("j", 9);
        __SH_RC.store(0, Ordering::SeqCst);
        __sh_while_last3 = __SH_RC.load(Ordering::SeqCst);
    }
    if __sh_while_ran2 { __SH_RC.store(__sh_while_last3, Ordering::SeqCst); } else { __SH_RC.store(0, Ordering::SeqCst); }
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
__sh_v_restore(__sh_vsnap4);
}
    __sh_print_words::<Word>(&[&[format!("while={}/{}", __sh_v_s("i"), __sh_v_i("j")).into()]]);
    __sh_v_set_s("k", "1");
    __SH_RC.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.clear();
    let mut __sh_pbuf5: Vec<u8> = Vec::new();
    {
    let __sh_oldout6 = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    __sh_puts("y\n");
    __sh_pbuf5 = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __sh_oldout6);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
}
    {
let __sh_vsnap7 = __sh_v_fork();
    let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = Some(Box::new(std::io::Cursor::new(__sh_pbuf5)));
    let _ = {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("k", __f.first().cloned().unwrap_or_default());
__SH_RC.store(i32::from(!__any), Ordering::SeqCst);
__any
};
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pipestatus.push(__SH_RC.load(Ordering::SeqCst));
__sh_v_restore(__sh_vsnap7);
}
    __sh_print_words::<Word>(&[&["read=1".into()]]);
    __SH_RC.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
}