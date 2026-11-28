use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;

static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static __SH_STDIN: std::sync::Mutex<Option<Box<dyn std::io::Read + Send>>> = std::sync::Mutex::new(None);
static __SH_STDIN_PATH: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false, unwind: false, at_line: 0 }) }; }

fn __sh_readline() -> (String, bool) {
    let mut buf: Vec<u8> = Vec::new();
    let mut one = [0u8; 1];
    let mut any = false;
    let src: Box<dyn std::io::Read + Send> = match __SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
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
    *__SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(r);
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
    fn text(&self) -> String {
        if let Some(n) = self.int { return n.to_string(); }
        if let Some(v) = &self.ints { return v.first().map(ToString::to_string).unwrap_or_default(); }
        if let Some(w) = &self.words { return w.first().map(ToString::to_string).unwrap_or_default(); }
        if let Some(m) = &self.assoc { return m.get("0").cloned().unwrap_or_default(); }
        self.s.clone()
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
            std::env::set_var(name, t);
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
        val = Some(e.val.text());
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

fn __sh_v_s(name: &str) -> String {
    match __sh_v_get(name) { Some(v) => v.val.text(), None => String::new() }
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

fn main() {
    {
        let __oldin = __SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let __oldinp = __SH_STDIN_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        *__SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = std::fs::File::open("alpha.txt").or_else(|_| std::fs::File::open("/dev/null")).ok().map(|f| Box::new(f) as Box<dyn std::io::Read + Send>);
        *__SH_STDIN_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::path::PathBuf::from("alpha.txt"));
        let _ = {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("l", __f.first().cloned().unwrap_or_default());
__SH_RC.store(i32::from(!__any), Ordering::SeqCst);
__any
};
        *__SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = __oldin;
        *__SH_STDIN_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = __oldinp;
    }
    println!("l={}", __sh_v_s("l"));
}