use std::sync::atomic::Ordering;
thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }


fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

/// bash's arithmetic coercion of a shell VALUE (base 0, like `strtol`):
/// surrounding blanks are ignored, an optional sign is honoured, `0x`/`0X`
/// selects hex, a leading `0` selects octal, everything else is decimal, and
/// a value that does not fit an `i64` WRAPS (bash is two's complement, not
/// saturating: `v=99999999999999999999` is 7766279631452241919). The empty
/// string is 0. Text bash would reject outright (`08`, `12abc`) is 0 here:
/// bash prints "value too great for base" and abandons the command, the one
/// divergence this helper keeps (it is the sibling of the division-by-zero
/// message, Â§13).
fn __sh_atoi(s: &str) -> i64 {
    let t = s.trim();
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (radix, digits) = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        (16u32, h)
    } else if body.len() > 1 && body.starts_with('0') {
        (8u32, &body[1..])
    } else {
        (10u32, body)
    };
    let mut acc: i64 = 0;
    let mut any = false;
    for c in digits.chars() {
        let Some(d) = c.to_digit(radix) else { return 0 };
        acc = acc.wrapping_mul(i64::from(radix)).wrapping_add(i64::from(d));
        any = true;
    }
    if !any {
        return 0;
    }
    if neg {
        acc.wrapping_neg()
    } else {
        acc
    }
}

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
    let oct = "012";
    let hex = "0x1f";
    let sp = " 7 ";
    let empty = "";
    let neg = __sh_neg(5);
    let pos = "+9";
    println!("oct={} hex={} sp={} empty={} neg={} pos={}", __sh_add(__sh_atoi(oct), 1), __sh_add(__sh_atoi(hex), 1), __sh_add(__sh_atoi(sp), 2), __sh_add(__sh_atoi(empty), 3), __sh_mul(neg, 2), __sh_sub(__sh_atoi(pos), 1));
    let max: i64 = 9_223_372_036_854_775_807;
    println!("wrap={}", __sh_mul(max, 10));
    __sh_print_words::<Word>(&[&[format!("{}\n", { let __v = __sh_mul(__sh_atoi(oct), __sh_atoi(hex)); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0i64 } else { __v } }).into()]]);
    __sh_print_words::<Word>(&[&[format!("{}\n", __sh_atoi("012")).into()]]);
    let n: i64 = { use std::convert::TryFrom as _; i64::try_from(oct.chars().count()).unwrap_or(i64::MAX) };
    println!("n={} n1={}", n, __sh_add(n, 1));
    __sh_print_words::<Word>(&[&[format!("{}\n", { let __v = (__sh_sub(__sh_atoi(hex), __sh_atoi(oct))).to_string(); if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { String::new() } else { __v } }).into()]]);
}