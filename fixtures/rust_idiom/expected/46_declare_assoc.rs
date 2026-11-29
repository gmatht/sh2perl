type Word = std::borrow::Cow<'static, str>;

thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new() }) }; }

fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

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

fn __sh_v_i(name: &str) -> i64 {
    match __sh_v_get(name) {
        Some(v) => match v.val.int {
            Some(n) => n,
            None => v.val.text().trim().parse::<i64>().unwrap_or(0),
        },
        None => 0,
    }
}

fn __sh_v_s(name: &str) -> String {
    match __sh_v_get(name) { Some(v) => v.val.text().into_owned(), None => String::new() }
}
fn __sh_v_set_s(name: &str, v: impl Into<String>) {
    __sh_v_put(name, __ShVal { s: v.into(), ..__ShVal::default() });
}

fn __sh_v_m(name: &str) -> std::collections::BTreeMap<String, String> {
    match __sh_v_get(name) {
        Some(v) => {
            if let Some(m) = v.val.assoc {
                m
            } else {
                let mut m = std::collections::BTreeMap::new();
                m.insert("0".to_string(), v.val.text().into_owned());
                m
            }
        }
        None => std::collections::BTreeMap::new(),
    }
}
fn __sh_v_set_m(name: &str, v: std::collections::BTreeMap<String, String>) {
    __sh_v_put(name, __ShVal { assoc: Some(v), ..__ShVal::default() });
}
fn __sh_v_m_get(name: &str, key: &str) -> String {
    __sh_v_m(name).get(key).cloned().unwrap_or_default()
}
fn __sh_v_m_set(name: &str, key: &str, val: &str) {
    let mut m = __sh_v_m(name);
    m.insert(key.to_string(), val.to_string());
    __sh_v_set_m(name, m);
}

fn __sh_v_m_keys(name: &str) -> Vec<Word> {
    __sh_v_m(name).keys().cloned().map(Word::from).collect()
}

fn __sh_vw_m<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<std::collections::BTreeMap<String, String>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_m(name));
    let r = f(&tmp);
    __sh_v_set_m(name, tmp.into_inner());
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
    { let __words: Vec<Word> = __sh_cat(&[vec!["[a]=v".into()], vec!["[b]=w".into()]] as &[Vec<Word>]); __sh_vw_m("map", |v| { let mut __m = v.borrow_mut(); __m.clear(); for __w in __words { if let Some(rest) = __w.strip_prefix('[') { if let Some(eq) = rest.find(']') { let __k = rest[..eq].to_string(); let __v = rest[eq + 2..].to_string(); __m.insert(__k, __v); } } } }); }
    println!("{} {}", __sh_v_m_get("map", "a"), __sh_v_m_get("map", "b"));
    __sh_v_m_set("map", "a", "V");
    println!("{}", __sh_v_m_get("map", "a"));
    println!("{}", (__sh_v_len("map")));
    __sh_v_set_s("n", "0");
    let __sh_items0: Vec<Word> = __sh_cat(&[__sh_v_m_keys("map")]);
    let mut __sh_i1: usize = 0;
    loop {
    if __sh_i1 >= __sh_items0.len() { break; }
        __sh_v_set_s("key", __sh_items0[__sh_i1].to_string());
        __sh_v_set_s("n", __sh_add(__sh_v_i("n"), { use std::convert::TryFrom as _; i64::try_from(__sh_v_s("key").chars().count()).unwrap_or(i64::MAX) }).to_string());
    __sh_i1 += 1;
    }
    println!("keys={}", __sh_v_s("n"));
}