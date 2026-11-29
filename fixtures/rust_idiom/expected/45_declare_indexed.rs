type Word = std::borrow::Cow<'static, str>;

thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new() }) }; }

fn __sh_cat(ws: &[Vec<Word>]) -> Vec<Word> {
    let mut o = Vec::new();
    for w in ws { o.extend(w.iter().cloned()); }
    o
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

fn main() {
    __sh_v_set_n("arr", vec![1, 2, 3]);
    println!("{} {}", ({ let __k = 0; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }), ({ let __k = 2; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }));
    println!("{}", (__sh_v_len("arr")));
    let __sh_items0: Vec<Word> = __sh_cat(&[{ let __v = __sh_v_w("arr"); let __s = 0usize; let __e = __v.len(); __v[__s..__e].to_vec() }]);
    let mut __sh_i1: usize = 0;
    loop {
    if __sh_i1 >= __sh_items0.len() { break; }
        __sh_v_set_s("v", __sh_items0[__sh_i1].to_string());
        println!("e={}", __sh_v_s("v"));
    __sh_i1 += 1;
    }
    { let __val = 20; __sh_vw_n("arr", |v| { let mut b = v.borrow_mut(); let i: usize = 1; if b.len() <= i { b.resize(i + 1, 0); } b[i] = __val; }); }
    println!("{}", ({ let __k = 1; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }));
    println!("{}", ({ let __k = -1; let __n = __sh_v_len("arr"); let __idx = if __k < 0 { __n + __k } else { __k }; if __idx < 0 || __idx >= __n { std::process::exit(1); } let __i = { use std::convert::TryFrom as _; usize::try_from(__idx).unwrap_or(0) }; __sh_v_n_at("arr", __i) }));
}