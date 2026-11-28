use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static __SH_OUT: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }

static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_atoi(s: &str) -> i64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<i64>().unwrap_or(0)
}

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
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_OUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

type Word = std::borrow::Cow<'static, str>;

fn main() {
    __sh_print_words(&[&["name=alice\n"]]);
    __sh_print_words(&[&["a-b\tc\n"]]);
    __sh_print_words(&[&["100%\n"]]);
    __sh_print_words(&[&["braces {a} and {b} stay literal\n"]]);
    __sh_print_words(&[&["n=42\n"]]);
    __sh_print_words(&[&["<x><y><z>"]]);
    __sh_print_words(&[&["7/0\n"]]);
    let mut i: i64 = 0;
    while { let __b = i < 2; __SH_RC.store(i32::from(!__b), Ordering::SeqCst); __b } {
        i = __sh_add(i, 1);
    }
    __sh_print_words::<Word>(&[&[format!("n={}\n", __sh_atoi(&i.to_string())).into()]]);
}