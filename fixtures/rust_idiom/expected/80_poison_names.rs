use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;



thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false, unwind: false, at_line: 0 }) }; }


fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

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
fn __sh_v_get(name: &str) -> Option<__ShVar> {
    __SH_VARS.with(|s| s.borrow().vars.get(name).cloned())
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
        __SH_CELLS.rc.store(1, Ordering::SeqCst);
    }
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
        __SH_CELLS.rc.store(1, Ordering::SeqCst);
    }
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

fn __sh_v_mark_readonly(name: &str) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty).readonly = true;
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
    arith_err: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_err: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    __sh_v_unwind_clear();
    __sh_v_set_s("handed", { let __v = (__sh_add(1, 1)).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } });
    __sh_v_export("handed");
    __sh_v_unwind_clear();
    __sh_v_set_s("fixed", { let __v = (__sh_add(2, 2)).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } });
    __sh_v_mark_readonly("fixed");
    __sh_v_unwind_clear();
    __sh_v_at(11);
    __sh_v_set_s("formed", ({ let __v = __sh_add(2, 3); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0i64 } else { __v } }).to_string());
    __sh_v_unwind_clear();
    __sh_v_at(12);
    __sh_v_set_s("dropped", { let __v = (__sh_add(3, 4)).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } });
    __sh_v_unwind_clear();
    __sh_v_at(13);
    __sh_v_unset("dropped");
    __sh_v_unwind_clear();
    __sh_v_at(14);
    __sh_v_set_s("dropped", { let __v = (__sh_add(4, 4)).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } });
    __sh_v_unwind_clear();
    __sh_v_at(15);
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        let __oldinp = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = std::fs::File::open("alpha.txt").or_else(|_| std::fs::File::open("/dev/null")).ok().map(|f| Box::new(f) as Box<dyn std::io::Read + Send>);
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = Some(std::path::PathBuf::from("alpha.txt"));
        'unwind: {
            if __sh_v_unwind_pending() { break 'unwind; }
    __sh_v_at(15);
            let _ = {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("fromread", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
};
        }
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = __oldinp;
    }
    __sh_v_unwind_clear();
    println!("handed={} fixed={} formed={} dropped={} fromread={}", __sh_v_s("handed"), __sh_v_s("fixed"), __sh_v_s("formed"), __sh_v_s("dropped"), __sh_v_s("fromread"));
    __sh_v_unwind_clear();
    let kept = __sh_add(4, 5);
    __sh_v_unwind_clear();
    println!("kept={kept}");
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