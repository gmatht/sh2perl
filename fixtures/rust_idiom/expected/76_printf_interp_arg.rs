use std::sync::atomic::Ordering;
thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }


fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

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
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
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
    arith_err: std::sync::atomic::AtomicBool,
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    arith_err: std::sync::atomic::AtomicBool::new(false),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
type Word = std::borrow::Cow<'static, str>;

fn main() {
    let b = "hi";
    __sh_print_words::<Word>(&[&[format!("p={}\n", __sh_add(2, 2)).into()]]);
    __sh_print_words::<Word>(&[&[format!("q={}\n", "hi").into()]]);
    __sh_print_words::<Word>(&[&[format!("r={b}x\n").into()]]);
    __sh_print_words::<Word>(&[&[format!("{}\n", { let __v = (__sh_mul(3, 4)).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } }).into()]]);
    __sh_print_words::<Word>(&[&[format!("s={}-done\n", __sh_add(2, 2)).into()]]);
    __sh_print_words(&[&["hi\n"]]);
    __sh_print_words(&[&["[   hi]\n"]]);
    __sh_print_words::<Word>(&[&[format!("7-t={}\n", "hi").into()]]);
}