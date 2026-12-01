use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;




thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new(), ro_trip: false }); }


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
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    let _ = std::fs::File::create("ef.txt");
    {
    }
    {
        let __oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().append(true).create(true).open("ef.txt").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["one"]]);
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __oldout);
    }
    {
    }
    match std::fs::File::open("ef.txt") {
        Ok(__sh_f) => {
            for __cl1 in std::io::BufRead::lines(std::io::BufReader::new(__sh_f)).map_while(std::result::Result::ok) {
                __sh_v_set_s("__cl1", __cl1);
                __sh_print_words::<Word>(&[&[__sh_v_s("__cl1").into()]]);
                __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            }
        }
        Err(_) => { __SH_CELLS.rc.store(1, Ordering::SeqCst); }
    }
    let _ = std::fs::File::create("ef.txt");
    {
    }
    {
        let __oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::OpenOptions::new().append(true).create(true).open("ef.txt").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["two"]]);
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __oldout);
    }
    {
        __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
    }
    match std::fs::File::open("ef.txt") {
        Ok(__sh_f) => {
            for __cl2 in std::io::BufRead::lines(std::io::BufReader::new(__sh_f)).map_while(std::result::Result::ok) {
                __sh_v_set_s("__cl2", __cl2);
                __sh_print_words::<Word>(&[&[__sh_v_s("__cl2").into()]]);
                __SH_CELLS.rc.store(i32::from(__sh_v_rc_trip()), Ordering::SeqCst);
            }
        }
        Err(_) => { __SH_CELLS.rc.store(1, Ordering::SeqCst); }
    }
    std::process::exit(__SH_CELLS.rc.load(Ordering::SeqCst));
}