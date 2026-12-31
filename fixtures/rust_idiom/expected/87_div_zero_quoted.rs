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

fn __sh_arith_at(a: i64, b: i64, is_mod: bool, line: u32, expr: &str, tok: &str) -> i64 {
    if b == 0 {
        __SH_CELLS.arith_err.store(true, Ordering::SeqCst);
        let who = std::env::args().next().unwrap_or_default();
        if line > 0 {
            eprintln!("{who}: line {line}: {expr}: division by 0 (error token is \"{tok}\")");
        } else {
            eprintln!("{who}: {expr}: division by 0 (error token is \"{tok}\")");
        }
        0
    } else if is_mod {
        a.wrapping_rem(b)
    } else {
        a.wrapping_div(b)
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
    arith_err: std::sync::atomic::AtomicBool,
    arith_word_fail: std::sync::atomic::AtomicBool,
    arith_skip: std::sync::atomic::AtomicU32,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_err: std::sync::atomic::AtomicBool::new(false),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
    arith_skip: std::sync::atomic::AtomicU32::new(0),
};
fn main() {
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    format!("div={}", __sh_arith_at(1, 0, false, 3, "1 / 0", "0")).into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 3;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__wf || __ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(3, Ordering::SeqCst); } }
    { let __ws = vec!["after".into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 4;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(4, Ordering::SeqCst); } }
    { let __sh_av0 = __sh_arith_at(1, 0, false, 5, "1 / 0", "0"); let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 5;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_v_set_s("x", __sh_av0.to_string()); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(5, Ordering::SeqCst); } }
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    format!("x={} rc={}", { let __t = __sh_v_s("x"); let __v: &str = __t.as_ref(); if __v.is_empty() { "unset".to_string() } else { __v.to_string() } }, __SH_CELLS.rc.load(Ordering::SeqCst)).into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 6;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__wf || __ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(6, Ordering::SeqCst); } }
    { let __pv = format!("{}\n", (__sh_arith_at(4, 0, false, 7, "4 / 0", "0"))); let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 7;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_print_words::<Word>(&[&[__pv.into()]], false); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(7, Ordering::SeqCst); } }
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    format!("rc={}", __SH_CELLS.rc.load(Ordering::SeqCst)).into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 8;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__wf || __ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(8, Ordering::SeqCst); } }
    __sh_v_set_s("y", "5");
    __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    { let __sh_av1 = __sh_arith_at(1, 0, false, 10, "1 / 0", "0"); let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 10;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_v_set_s("y", __sh_av1.to_string()); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(10, Ordering::SeqCst); } }
    { let __ws = vec!["after-y".into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 10;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(10, Ordering::SeqCst); } }
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    format!("y={}", __sh_v_s("y")).into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 11;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__wf || __ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(11, Ordering::SeqCst); } }
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    format!("a={}b", __sh_arith_at(1, 0, false, 12, "1 / 0", "0")).into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 12;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__wf || __ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(12, Ordering::SeqCst); } }
    { let __ws = vec!["same-line".into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 12;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(12, Ordering::SeqCst); } }
    { let __ws = vec!["end".into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __sk = __SH_CELLS.arith_skip.load(Ordering::SeqCst); let __same = __sk != 0 && __sk == 13;
 if __sk != 0 && !__same { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__same && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(if __same { 1 } else { i32::from(__ae) }, Ordering::SeqCst);
 if __ae { __SH_CELLS.arith_skip.store(13, Ordering::SeqCst); } }
    { __SH_CELLS.arith_word_fail.store(false, Ordering::SeqCst); let __ws = vec![
    "line0=0 ok".into()]; let __ae = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); let __wf = __SH_CELLS.arith_word_fail.swap(false, Ordering::SeqCst); if __SH_CELLS.arith_skip.load(Ordering::SeqCst) != 0 { __SH_CELLS.arith_skip.store(0, Ordering::SeqCst); }
 if !__wf && !__ae { __sh_print_words::<Word>(&[__ws.as_slice()], true); }
 __SH_CELLS.rc.store(i32::from(__wf || __ae), Ordering::SeqCst); }
    std::process::exit(__SH_CELLS.rc.load(Ordering::SeqCst));
}