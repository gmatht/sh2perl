use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;



thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new() }) }; }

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

fn __sh_read_fields<'a>(line: &'a str, ifs: &str, n: usize) -> Vec<&'a str> {
    // The fields are SLICES of the line, not copies: `read -r a b` only ever
    // splits text it already holds, so the words borrow it (`&'a str`) instead
    // of allocating a `String` per field. The last field is the remainder.
    if n <= 1 || ifs.is_empty() { return vec![line]; }
    let ws = ifs.chars().all(|c| c == ' ' || c == '\t' || c == '\n');
    let ch: Vec<char> = line.chars().collect();
    // byte offset of every char, plus the end of the string
    let mut starts: Vec<usize> = line.char_indices().map(|(i, _)| i).collect();
    starts.push(line.len());
    let at = |i: usize| -> usize { starts[i.min(starts.len() - 1)] };
    let is_sep = |c: char| ifs.contains(c);
    let mut fields: Vec<&'a str> = Vec::new();
    let mut i = 0;
    while i < ch.len() && is_sep(ch[i]) { i += 1; }
    while fields.len() + 1 < n && i < ch.len() {
        let start = i;
        while i < ch.len() && !is_sep(ch[i]) { i += 1; }
        fields.push(&line[at(start)..at(i)]);
        if i >= ch.len() { break; }
        i += 1;
        if ws { while i < ch.len() && is_sep(ch[i]) { i += 1; } }
    }
    fields.push(&line[at(i)..]);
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


/// Every piece of shell runtime state, behind ONE lock. The fields are
/// exactly the ones this program uses: an unused field would be dead code.
struct __ShState {
    stdin: Option<Box<dyn std::io::Read + Send>>,
    stdin_path: Option<std::path::PathBuf>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    stdin: None,
    stdin_path: None,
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
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        let __oldinp = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = std::fs::File::open("alpha.txt").or_else(|_| std::fs::File::open("/dev/null")).ok().map(|f| Box::new(f) as Box<dyn std::io::Read + Send>);
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = Some(std::path::PathBuf::from("alpha.txt"));
        let _ = {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("l", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
};
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = __oldinp;
    }
    println!("l={}", __sh_v_s("l"));
}
/// The field separator a split uses, read at RUN time as bash does.
///
/// An UNSET `IFS` means the default three whitespace characters; an EMPTY one
/// disables word splitting entirely (the split helpers already return the word
/// unchanged for an empty separator); anything else (a script's `IFS=:`) is the
/// separator set. `IFS` is on the promotion poison list, so it is always the
/// store's entry and this read can never be shadowed by a `let`.
fn __sh_ifs() -> std::borrow::Cow<'static, str> {
    // a BORROWED default: the unset case allocates nothing at all, and the
    // call sites take `&__sh_ifs()` as the `&str` they need
    if __sh_v_get("IFS").is_some() {
        std::borrow::Cow::Owned(__sh_v_s("IFS"))
    } else {
        std::borrow::Cow::Borrowed(" \t\n")
    }
}