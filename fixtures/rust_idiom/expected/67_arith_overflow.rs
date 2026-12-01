use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;




thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new() }); }


fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }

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
    let mut used = false;
    __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

fn __sh_div(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_CELLS.arith_err.store(true, Ordering::SeqCst); 0 } else { a.wrapping_div(b) }
}

fn __sh_mod(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_CELLS.arith_err.store(true, Ordering::SeqCst); 0 } else { a.wrapping_rem(b) }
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

fn __sh_v_n(name: &str) -> Vec<i64> {
    match __sh_v_get(name) {
        Some(v) => {
            if let Some(n) = v.val.ints { return n; }
            if let Some(i) = v.val.int { return vec![i]; }
            __sh_v_w(name).iter().map(|w| w.trim().parse::<i64>().unwrap_or(0)).collect()
        }
        None => Vec::new(),
    }
}
fn __sh_v_set_n(name: &str, v: Vec<i64>) {
    __sh_v_put(name, __ShVal { ints: Some(v), ..__ShVal::default() });
}
fn __sh_v_n_at(name: &str, i: usize) -> i64 {
    __sh_v_n(name).get(i).copied().unwrap_or(0)
}
fn __sh_vw_n<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<Vec<i64>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_n(name));
    let r = f(&tmp);
    __sh_v_set_n(name, tmp.into_inner());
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
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_err: std::sync::atomic::AtomicBool::new(false),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    let max: i64 = 9_223_372_036_854_775_807;
    let b: i64 = __sh_add(max, 1);
    println!("add={b}");
    __sh_print_words::<Word>(&[&[format!("add={b}\n").into()]]);
    let min: i64 = __sh_add(max, 1);
    let nb: i64 = __sh_sub(min, 1);
    println!("sub={nb}");
    println!("neg={}", __sh_neg(min));
    let mut inc: i64 = 9_223_372_036_854_775_807;
    inc = __sh_add(inc, 1);
    println!("inc={inc}");
    let mut mul: i64 = 4_611_686_018_427_387_904;
    mul = __sh_mul(mul, 4);
    println!("mul={mul}");
    { let __val = 9_223_372_036_854_775_807; __sh_vw_n("arr", |v| { let mut b = v.borrow_mut(); let i: usize = 0; if b.len() <= i { b.resize(i + 1, 0); } b[i] = __val; }); }
    println!("seed={}", ({ let __k = 0; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }));
    { let __val = __sh_add(__sh_v_n_at("arr", 0), 1); __sh_vw_n("arr", |v| { let mut b = v.borrow_mut(); let i: usize = 0; if b.len() <= i { b.resize(i + 1, 0); } b[i] = __val; }); }
    println!("arr={}", ({ let __k = 0; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }));
    let mut c: i64 = 9_223_372_036_854_775_807;
    let mut i = 0;
    while { let __b = i < 3; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        c = __sh_add(c, 1);
        i = __sh_add(i, 1);
    }
    println!("loop={c}");
    let mut s: i64 = 9_223_372_036_854_775_807;
    let __sh_arith_v2 = { let __v = 0; __sh_v_set_i("k", __v); __v };
    let __n3 = if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v2 };
    __SH_CELLS.rc.store(i32::from(__n3 == 0), Ordering::SeqCst);
    while { let __b = __sh_v_i("k") < 3; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        s = __sh_add(s, 1);
        let __sh_arith_v6 = { let __o = __sh_v_i("k"); __sh_v_set_i("k", __sh_add(__sh_v_i("k"), 1)); __o };
        let __n7 = if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v6 };
        __SH_CELLS.rc.store(i32::from(__n7 == 0), Ordering::SeqCst);
    }
    println!("cfor={s}");
    let sh = 1;
    println!("shift={}", __sh_shl(sh, 65));
    println!("shneg={}", __sh_shl(sh, __sh_neg(1)));
    println!("shrneg={}", __sh_shr(8, __sh_neg(1)));
    println!("divmin={}", __sh_div(min, __sh_neg(1)));
    println!("modmin={}", __sh_mod(min, __sh_neg(1)));
    println!("mulmin={}", __sh_mul(min, __sh_neg(1)));
    println!("after");
}