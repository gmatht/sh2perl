//! The emitted Rust runtime, as real code in this crate.
//!
//! A generated program carries its own pruned copy of the `__sh_*` helpers it
//! needs — that is what makes it a single self-contained file. Those helpers
//! used to exist ONLY as string literals inside `rust_backend::helper_source`,
//! so the compiler never saw them and the only way to exercise one was to
//! render a shell program, write a Rust file and run it.
//!
//! This module is the definition. Every helper group the renderer can emit is
//! here as ordinary Rust (`pub fn` / `pub struct` / `pub static`), and the
//! renderer now takes its text FROM this file (`group(key)`), so there is ONE
//! copy: an edit here changes the emitted program, and an edit anywhere else
//! cannot disagree with it. The state the runtime owns — `Word`, the word and
//! variable stores, the sink, the status cells — is declared here too, with the
//! same text a generated program emits, which is what lets the state-touching
//! helpers be real code instead of literals.
//!
//! `cargo build` type-checks all of it; `cargo test` drives the helpers
//! directly (see the tests at the bottom), constructing whatever state they
//! need inside the test and never going through a generated program.
//!
//! The one shape that cannot be one item per name is the small set of helpers
//! the renderer emits in two ALTERNATIVE versions (`__sh_print_words` with and
//! without the escape arm, `__sh_v_put`/`__sh_v_unset` with and without the
//! readonly arm): a program has exactly one of each, so each variant lives in
//! its own submodule here and the group carries the variant the renderer asks
//! for.

use std::sync::atomic::Ordering;
// The `print_words` / `v_put` / `v_unset` variants live in submodules because
// a program has exactly one of each; the plain shapes are aliased here so the
// groups that CALL them (the store, the print helpers) resolve in this crate
// the same way they do in a generated program.
pub use g_print_words::__sh_print_words;
pub use g_vars_put::__sh_v_put;
pub use g_vars_unset::__sh_v_unset;

// @@sh_rt:decl
pub type Word = std::borrow::Cow<'static, str>;
pub static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub static __SH_ARGV: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub static __SH_OUT: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
pub static __SH_STDIN: std::sync::Mutex<Option<Box<dyn std::io::Read + Send>>> = std::sync::Mutex::new(None);
pub static __SH_STDIN_PATH: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
pub static __SH_BG: std::sync::Mutex<Vec<(u32, std::process::Child)>> = std::sync::Mutex::new(Vec::new());
pub static __SH_BGTHREADS: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());
pub static __SH_PIPESTATUS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());
/// The registered EXIT handlers, as LOWERED code: a body the renderer could
/// translate at render time is a plain `fn()` item (it touches the store,
/// never a frame local, so a nested item in `main` is enough). A body that
/// has to stay shell TEXT (a computed word — `trap "$x" EXIT`) is wrapped in
/// a closure that shells out, by the program itself, so a program with only
/// translatable handlers names no shell at all.
pub static __SH_TRAPS: std::sync::Mutex<Vec<Box<dyn FnMut() + Send>>> = std::sync::Mutex::new(Vec::new());
pub static __SH_BGPID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static __SH_ARITH_SKIP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static __SH_RET: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
thread_local! { pub static __SH_VARS: std::cell::RefCell<__ShStore> = const { std::cell::RefCell::new(__ShStore { vars: std::collections::BTreeMap::new(), ro_trip: false, unwind: false, at_line: 0 }) }; }
thread_local! { pub static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }

// The MERGED shapes: a generated program folds the statics above into these two
// when it reaches more than one of them (`merge_state_stores` /
// `merge_atomic_cells` do that per program). The module declares the UNION so
// every group compiles here, and so the tests can drive the merged accessors
// directly — the field names and types are the merge tables' own.
pub struct __ShState {
    argv: Vec<String>,
    out: Option<Vec<u8>>,
    stdin: Option<Box<dyn std::io::Read + Send>>,
    stdin_path: Option<std::path::PathBuf>,
    pipestatus: Vec<i32>,
    traps: Vec<std::borrow::Cow<'static, str>>,
    bg: Vec<(u32, std::process::Child)>,
    bgthreads: Vec<std::thread::JoinHandle<()>>,
    ret: String,
}
pub static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    argv: Vec::new(),
    out: None,
    stdin: None,
    stdin_path: None,
    pipestatus: Vec::new(),
    traps: Vec::new(),
    bg: Vec::new(),
    bgthreads: Vec::new(),
    ret: String::new(),
});
pub struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
    bgpid: std::sync::atomic::AtomicI32,
    arith_err: std::sync::atomic::AtomicBool,
    arith_word_fail: std::sync::atomic::AtomicBool,
}
pub static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    bgpid: std::sync::atomic::AtomicI32::new(0),
    arith_err: std::sync::atomic::AtomicBool::new(false),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
// @@sh_rt:enddecl

// @@sh_rt:key=lines
pub fn __sh_lines(s: &str) -> Vec<Word> {
    s.split('\n').map(|x| Word::Owned(x.to_string())).collect()
}
// @@sh_rt:endkey

// @@sh_rt:key=q
pub fn __sh_q(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    o.push('\'');
    for c in s.chars() {
        if c == '\'' { o.push_str("'\\''"); } else { o.push(c); }
    }
    o.push('\'');
    o
}
// @@sh_rt:endkey

// @@sh_rt:key=q_printf
pub fn __sh_q_printf(s: &str) -> String {
    if s.is_empty() { return "''".to_string(); }
    let mut ansi = false;
    for c in s.chars() {
        if (c as u32) < 32 || c as u32 == 127 { ansi = true; }
    }
    if ansi {
        // control chars — bash switches to $'...' ANSI-C quoting
        use std::fmt::Write as _;
        let mut body = String::new();
        for c in s.chars() {
            match c {
                '\n' => body.push_str("\\n"),
                '\t' => body.push_str("\\t"),
                '\r' => body.push_str("\\r"),
                '\'' => body.push_str("\\'"),
                '\\' => body.push_str("\\\\"),
                c if (c as u32) < 32 || c as u32 == 127 => { let _ = write!(body, "\\x{:02x}", c as u32); }
                _ => body.push(c),
            }
        }
        return format!("$'{}'", body);
    }
    // plain word — backslash-escape the shell metachars bash %q escapes
    let mut o = String::new();
    for c in s.chars() {
        match c {
            ' ' | '\'' | '\\' | '"' | '$' | '`' => { o.push('\\'); o.push(c); }
            _ => o.push(c),
        }
    }
    o
}
// @@sh_rt:endkey

// @@sh_rt:key=wq
pub fn __sh_wq<W: AsRef<str>>(ws: &[W]) -> String {
    let mut o = String::new();
    for (i, w) in ws.iter().enumerate() {
        if i > 0 { o.push(' '); }
        o.push('\'');
        for c in w.as_ref().chars() {
            if c == '\'' { o.push_str("'\\''"); } else { o.push(c); }
        }
        o.push('\'');
    }
    o
}
// @@sh_rt:endkey

// @@sh_rt:key=cat
pub fn __sh_cat(ws: &[Vec<Word>]) -> Vec<Word> {
    let mut o = Vec::new();
    for w in ws { o.extend(w.iter().cloned()); }
    o
}
// @@sh_rt:endkey

// @@sh_rt:key=pow
pub fn __sh_pow(a: i64, b: i64) -> i64 {
    if b <= 0 { return 1; }
    if let Ok(e) = u32::try_from(b) { return a.wrapping_pow(e); }
    let mut r: i64 = 1;
    let mut base = a;
    let mut e = b;
    while e > 0 {
        if e & 1 == 1 { r = r.wrapping_mul(base); }
        e >>= 1;
        if e > 0 { base = base.wrapping_mul(base); }
    }
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=add
pub fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }
// @@sh_rt:endkey

// @@sh_rt:key=sub
pub fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }
// @@sh_rt:endkey

// @@sh_rt:key=mul
pub fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }
// @@sh_rt:endkey

// @@sh_rt:key=neg
pub fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }
// @@sh_rt:endkey

// @@sh_rt:key=shl
pub fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }
// @@sh_rt:endkey

// @@sh_rt:key=shr
pub fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }
// @@sh_rt:endkey

// @@sh_rt:key=div
pub fn __sh_div(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_div(b) }
}
// @@sh_rt:endkey

// @@sh_rt:key=mod
pub fn __sh_mod(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_rem(b) }
}
// @@sh_rt:endkey

// @@sh_rt:key=arith_at
pub fn __sh_arith_at(a: i64, b: i64, is_mod: bool, line: u32, expr: &str, tok: &str) -> i64 {
    if b == 0 {
        __SH_ARITH_ERR.store(true, Ordering::SeqCst);
        let who = std::env::args().next().unwrap_or_default();
        if line > 0 {
            eprintln!("{who}: line {line}: {expr}: division by 0 (error token is \"{tok}\")");
        } else {
            eprintln!("{who}: {expr}: division by 0 (error token is \"{tok}\")");
        }
        0
    } else if is_mod {
        a.wrapping_rem(b)
    } else {
        a.wrapping_div(b)
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=bigw64
pub fn __sh_w64(v: num_bigint::BigInt) -> num_bigint::BigInt {
    use num_bigint::BigInt;
    let m = BigInt::from(1u8) << 64usize;
    let mut r = v % &m;
    if r < BigInt::from(0) { r += &m; }
    let half = BigInt::from(1u8) << 63usize;
    if r >= half { r -= &m; }
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=printf_b
pub fn __sh_printf_b(s: &str) -> String { __sh_echo_esc(s) }
// @@sh_rt:endkey

// @@sh_rt:key=echo_esc
pub fn __sh_echo_esc(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut idx = 0;
    while idx < chars.len() {
        if chars[idx] == '\\' && idx + 1 < chars.len() {
            idx += 1;
            match chars[idx] {
                'n' => out.push('\n'), 't' => out.push('\t'), 'r' => out.push('\r'),
                'a' => out.push('\x07'), 'b' => out.push('\x08'), 'f' => out.push('\x0c'),
                'v' => out.push('\x0b'), 'e' => out.push('\x1b'), '\\' => out.push('\\'),
                'c' => return out,
                '0'..='7' => {
                    let mut num = 0; let mut nk = 0;
                    while nk < 3 && idx + nk < chars.len() && chars[idx + nk].is_ascii_digit() && chars[idx + nk] <= '7' {
                        num = num * 8 + (chars[idx + nk] as u32 - '0' as u32); nk += 1;
                    }
                    out.push(char::from_u32(num & 0xff).unwrap_or('\0'));
                    idx += nk - 1;
                }
                'x' => {
                    let mut num = 0; let mut nk = 0;
                    while nk < 2 && idx + 1 + nk < chars.len() && chars[idx + 1 + nk].is_ascii_hexdigit() {
                        num = num * 16 + chars[idx + 1 + nk].to_digit(16).unwrap(); nk += 1;
                    }
                    if nk > 0 { out.push(char::from_u32(num).unwrap_or('\0')); idx += nk; }
                    else { out.push('x'); }
                }
                lit => { out.push('\\'); out.push(lit); }
            }
            idx += 1;
        } else { out.push(chars[idx]); idx += 1; }
    }
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=num_i64
pub fn __sh_i64(n: usize) -> i64 {
    use std::convert::TryFrom as _;
    i64::try_from(n).unwrap_or(i64::MAX)
}
// @@sh_rt:endkey

// @@sh_rt:key=atoi
/// bash's arithmetic coercion of a shell VALUE (base 0, like `strtol`):
/// surrounding blanks are ignored, an optional sign is honoured, `0x`/`0X`
/// selects hex, a leading `0` selects octal, everything else is decimal, and
/// a value that does not fit an `i64` WRAPS (bash is two's complement, not
/// saturating: `v=99999999999999999999` is 7766279631452241919). The empty
/// string is 0. Text bash would reject outright (`08`, `12abc`) is 0 here:
/// bash prints "value too great for base" and abandons the command, the one
/// divergence this helper keeps (it is the sibling of the division-by-zero
/// message, §13).
pub fn __sh_atoi(s: &str) -> i64 {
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
// @@sh_rt:endkey

// @@sh_rt:key=atou
pub fn __sh_atou(s: &str) -> u64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u64>().unwrap_or(0)
}
// @@sh_rt:endkey

// @@sh_rt:key=atof
pub fn __sh_atof(s: &str) -> f64 {
    s.trim().parse().unwrap_or(0.0)
}
// @@sh_rt:endkey

// @@sh_rt:key=print_words
pub mod g_print_words {
use super::*;
pub fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool, esc: bool) {
    // a word's `$((…))` arith expansion FAILED (an empty positional
    // makes the expanded text a syntax error) — bash suppresses the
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
    if esc { s = __sh_echo_esc(&s); }
    if nl { s.push('\n'); }
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_OUT.lock().unwrap().as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}
}
// @@sh_rt:endkey

// @@sh_rt:key=print_words_noesc
pub mod g_print_words_noesc {
use super::*;
pub fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool) {
    // no echo in this program used -e: there is no unescape arm and no
    // `__sh_echo_esc` dependency, and no argument to pass for one.
    // a word's `$((…))` arith expansion FAILED (an empty positional
    // makes the expanded text a syntax error) — bash suppresses the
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
    if nl { s.push('\n'); }
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_OUT.lock().unwrap().as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}
}
// @@sh_rt:endkey

// @@sh_rt:key=nonempty
/// The `[ -n WORD ]` / `[ WORD ]` test as a named predicate: spelled
/// `!word.is_empty()` inline it makes every `if`/`else` over it a
/// `clippy::if_not_else` finding, and the negation is the test, not a typo.
pub fn __sh_nonempty(s: &str) -> bool { !s.is_empty() }

// @@sh_rt:endkey

// @@sh_rt:key=local_guard
pub fn __sh_local_guard(names: &'static [&'static str]) -> __ShLocalGuard {
    __ShLocalGuard::new(names)
}
pub struct __ShLocalGuard { saved: Vec<(&'static str, Option<__ShVar>)> }
impl __ShLocalGuard {
    fn new(names: &'static [&'static str]) -> Self {
        let got: Vec<Option<__ShVar>> = __SH_VARS.with(|s| {
            let mut st = s.borrow_mut();
            names.iter().map(|n| st.vars.remove(*n)).collect()
        });
        Self { saved: names.iter().copied().zip(got).collect() }
    }
}
impl Drop for __ShLocalGuard {
    fn drop(&mut self) {
        let mut gone = Vec::new();
        let mut back = Vec::new();
        for (n, v) in self.saved.drain(..) {
            match v {
                Some(v) => back.push((n, v)),
                None => gone.push(n),
            }
        }
        for (n, v) in back {
            __sh_v_restore_one(n, Some(v));
        }
        for n in gone {
            __sh_v_restore_one(n, None);
        }
    }
}

// @@sh_rt:endkey

// @@sh_rt:key=puts
pub fn __sh_puts(s: &str) {
    // constant-echo path for a program that DOES use a redirect/capture
    // sink: the caller has already joined the words and applied -n/-e,
    // so this only routes to the active sink before stdout. (A
    // runtime-free program emits a bare print! instead and never calls
    // this.)
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_OUT.lock().unwrap().as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}
// @@sh_rt:endkey

// @@sh_rt:key=printf_conv
pub fn __sh_printf_conv(conv: char, flags: &str, want: usize, p: i64, arg: &str) -> Option<String> {
    let pu = usize::try_from(p).unwrap_or(0);
    let left = flags.contains('-');
    let zero = flags.contains('0');
    // PREFIX is the sign or the `x`/`X` base marker: bash puts it BEFORE the
    // zero fill, so `%#08x` of 255 is `0x0000ff` and `%+05d` of 42 is
    // `+0042`, never `0000ff0x`. The `0` of `%#o` is NOT a prefix — C counts
    // it as a digit, and `%#.3o` of 8 is `010`, so it stays in the body.
    let mut prefix = String::new();
    let numeric = matches!(conv, 'd' | 'i' | 'u' | 'o' | 'x' | 'X');
    let mut body = match conv {
        's' => {
            // `%s` precision is a MAXIMUM width (bash truncates), and the `0`
            // flag is IGNORED for it: `%05s` of `ab` is `   ab`.
            let mut s = String::from(arg);
            if p >= 0 { s = s.chars().take(pu).collect(); }
            s
        }
        'b' => {
            // `%b` expands the VALUE's backslashes first, then precision
            // truncates the EXPANDED text (`%.3b` of `abcdef` is `abc`); the
            // `0` flag is ignored here too (`%010b` of `ab` is spaces).
            let mut s = __sh_printf_b(arg);
            if p >= 0 { s = s.chars().take(pu).collect(); }
            s
        }
        'c' => arg.chars().next().map(String::from).unwrap_or_default(),
        'd' | 'i' => {
            // INTEGER precision is a MINIMUM DIGIT COUNT (`%.3d` of -7 is
            // `-007`); the sign lives in the prefix so zeros fill after it.
            let v = __sh_atoi(arg);
            if v < 0 { prefix.push('-'); }
            else if flags.contains('+') { prefix.push('+'); }
            else if flags.contains(' ') { prefix.push(' '); }
            // `i128::from`, not `as i128`: the widening is infallible and
            // clippy's `cast_lossless` is part of the -D warnings gate.
            i128::from(v).unsigned_abs().to_string()
        }
        'u' => format!("{}", __sh_atou(arg)),
        'o' => {
            let mut s = format!("{:o}", __sh_atou(arg));
            // `%#o` adds one leading 0, except for the value 0 (`%#o` of 0
            // is `0`, not `00`)
            if flags.contains('#') && s != "0" { s.insert(0, '0'); }
            s
        }
        'x' | 'X' => {
            let s = if conv == 'x' { format!("{:x}", __sh_atou(arg)) }
                    else { format!("{:X}", __sh_atou(arg)) };
            if flags.contains('#') && s != "0" {
                if conv == 'x' { prefix.push_str("0x"); } else { prefix.push_str("0X"); }
            }
            s
        }
        // `%f %F %g %G %e %E` are valid bash conversions this backend CANNOT
        // reproduce, so it REFUSES them instead of printing an approximation.
        // Measured against this machine's bash: Rust's `format!` agrees on 48
        // of 98 probed `%f` cases, 4 of 70 `%e` and 3 of 70 `%g` — `%.2f` of
        // 1e300 differs in the digit string itself (glibc prints
        // …086…6144, Rust …0525…0160), and `%#.0f` of 1.5 is `2.` in bash but
        // `2` in Rust. Reproducing glibc's shortest-form and tie rules would
        // be a second dtoa implementation, so the honest answer is to warn and
        // stop, exactly like bash's bad-directive path.
        'f' | 'F' | 'g' | 'G' | 'e' | 'E' => {
            eprintln!("sh2: printf: `%{conv}': floating-point conversions are not supported by this backend");
            return None;
        }
        // `%q` is REFUSED for the same reason, one step short of matching:
        // `__sh_q_printf` escapes for OUR replay (space, quote, backslash,
        // dollar, backtick) while bash's `%q` has its own rule set — it also
        // escapes `*`, `?`, `[`, `~`, `!`, `#`, `` ` ``, and switches to
        // `$'…'` for control characters by its own rules (`printf '%q' '*'`
        // is `\*`; ours would print `*`). Reusing it would print a quote bash
        // never produces, so it is refused rather than approximated.
        'q' => {
            eprintln!("sh2: printf: `%q': shell-quoting conversion is not supported by this backend");
            return None;
        }
        // bash: `printf '[%y]' a` prints `[`, warns ``invalid format
        // character`` and stops. Same shape, so no silent pass-through.
        _ => {
            eprintln!("sh2: printf: `{conv}': invalid format character");
            return None;
        }
    };
    // integer precision pads the DIGITS, after any sign/`0x` prefix
    if numeric && p >= 0 { while body.len() < pu { body.insert(0, '0'); } }
    let mut piece = format!("{prefix}{body}");
    let plen = piece.chars().count();
    if want > plen {
        let pad = want - plen;
        piece = if left {
            format!("{piece}{}", " ".repeat(pad))
        } else if zero && numeric && p < 0 {
            // the `0` flag is IGNORED once a precision is given, for integer
            // conversions: `%08.3d` of 7 is `     007`, not `00000007`
            format!("{prefix}{}{body}", "0".repeat(pad))
        } else {
            format!("{}{piece}", " ".repeat(pad))
        };
    }
    Some(piece)
}
// @@sh_rt:endkey

// @@sh_rt:key=printf
pub fn __sh_printf<W: AsRef<str>>(fmt: &str, args: &[W]) -> String {
    let mut out = String::new();
    let mut ai = 0usize;
    loop {
        let start_ai = ai;
        let ch: Vec<char> = fmt.chars().collect();
        let mut i = 0;
        while i < ch.len() {
            let c = ch[i];
            if c == '\\' && i + 1 < ch.len() {
                i += 1;
                match ch[i] {
                    'n' => out.push('\n'), 't' => out.push('\t'), 'r' => out.push('\r'),
                    'a' => out.push('\x07'), 'b' => out.push('\x08'), 'f' => out.push('\x0c'),
                    'v' => out.push('\x0b'), 'e' => out.push('\x1b'), '\\' => out.push('\\'),
                    '0'..='7' => {
                        let mut n = 0; let mut k = 0;
                        while k < 3 && i + k < ch.len() && ch[i + k].is_ascii_digit() && ch[i + k] <= '7' {
                            n = n * 8 + (ch[i + k] as u32 - '0' as u32); k += 1;
                        }
                        out.push(char::from_u32(n & 0xff).unwrap_or('\0'));
                        i += k - 1;
                    }
                    'x' => {
                        let mut n = 0; let mut k = 0;
                        while k < 2 && i + 1 + k < ch.len() && ch[i + 1 + k].is_ascii_hexdigit() {
                            n = n * 16 + ch[i + 1 + k].to_digit(16).unwrap(); k += 1;
                        }
                        if k > 0 { out.push(char::from_u32(n).unwrap_or('\0')); i += k; }
                        else { out.push('x'); }
                    }
                    _ => { out.push('\\'); out.push(ch[i]); }
                }
                i += 1;
                continue;
            }
            if c == '%' && i + 1 < ch.len() {
                let mut jp = i + 1;
                let mut flags = String::new();
                while jp < ch.len() && "-+ 0#".contains(ch[jp]) { flags.push(ch[jp]); jp += 1; }
                // A width held as a NUMBER: `%*` takes it from the argument
                // list, a digit run takes it from the format, and a NEGATIVE
                // width means `-` (left justify) on the absolute value — the
                // same rules the render-time specialization settles. Wider
                // than any output, saturating so a silly `%99999999999d` never
                // panics a debug build.
                let mut width: i64 = 0;
                if jp < ch.len() && ch[jp] == '*' {
                    jp += 1;
                    // a `'*'` width is read, not owned: the word is borrowed
                    // out of the argument list
                    let wv = args.get(ai).map_or("", <W as AsRef<str>>::as_ref);
                    ai += 1;
                    width = wv.trim().parse().unwrap_or(0);
                }
                while jp < ch.len() && ch[jp].is_ascii_digit() {
                    width = width.saturating_mul(10).saturating_add(ch[jp] as i64 - '0' as i64);
                    jp += 1;
                }
                if width < 0 {
                    if !flags.contains('-') { flags.push('-'); }
                    width = -width;
                }
                // Precision: -1 is "none", 0 is an explicit `.0`, `.*` reads a
                // negative value as "no precision".
                let mut prec: i64 = -1;
                if jp < ch.len() && ch[jp] == '.' {
                    jp += 1;
                    if jp < ch.len() && ch[jp] == '*' {
                        jp += 1;
                        // a `'*'` precision is read, not owned
                        let pv = args.get(ai).map_or("", <W as AsRef<str>>::as_ref);
                        ai += 1;
                        let pn: i64 = pv.trim().parse().unwrap_or(0);
                        prec = if pn < 0 { -1 } else { pn };
                    } else {
                        prec = 0;
                        while jp < ch.len() && ch[jp].is_ascii_digit() {
                            prec = prec.saturating_mul(10).saturating_add(ch[jp] as i64 - '0' as i64);
                            jp += 1;
                        }
                    }
                }
                // C LENGTH MODIFIERS (`%lld`, `%zu`, `%hhd`) — skip them:
                // an unconsumed 'l' leaked into the output verbatim
                // (corpus-c 008_sized_ints printed "4000000000ld")
                while jp < ch.len() && "lhLzjt".contains(ch[jp]) { jp += 1; }
                if jp >= ch.len() { out.push('%'); break; }
                let conv = ch[jp];
                i = jp + 1;
                if conv == '%' { out.push('%'); continue; }
                // the conversion argument is borrowed for the call below;
                // nothing here ever needs an owned copy of a word
                let arg = args.get(ai).map_or("", <W as AsRef<str>>::as_ref);
                ai += 1;
                let want: usize = usize::try_from(width).unwrap_or(0);
                let p = prec;
                let Some(piece) = __sh_printf_conv(conv, &flags, want, p, arg) else {
                    // Already documented where it is decided, inside
                    // __sh_printf_conv: bash rejects an unknown directive, and
                    // a valid one this backend cannot render faithfully
                    // (`%f %F %g %G %e %E`, `%q`) is refused the same way.
                    // Both STOP the output here, as a bad directive does — no
                    // approximate value is ever printed.
                    return out;
                };
                out.push_str(&piece);
                continue;
            }
            out.push(c);
            i += 1;
        }
        if ai >= args.len() || ai == start_ai { break; }
    }
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=capture
pub fn __sh_capture(cmd: &str) -> String {
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    c.stdin(std::process::Stdio::inherit());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    match c.output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Err(_) => String::new(),
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=cap_bytes
pub fn __sh_cap_bytes(cmd: &str, input: Option<&[u8]>) -> Vec<u8> {
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    c.stdout(std::process::Stdio::piped());
    if input.is_some() { c.stdin(std::process::Stdio::piped()); }
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let Ok(mut ch) = c.spawn() else { return Vec::new() };
    if let Some(data) = input {
        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, data); }
    }
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    let _ = ch.wait();
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=capture_rc
pub fn __sh_capture_rc(cmd: &str) -> (String, i32) {
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    c.stdout(std::process::Stdio::piped());
    c.stdin(std::process::Stdio::inherit());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let Ok(mut ch) = c.spawn() else { return (String::new(), 1) };
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    let rc = ch.wait().map_or(1, __sh_status);
    let mut s = String::from_utf8_lossy(&out).into_owned();
    while s.ends_with('\n') { s.pop(); }
    (s, rc)
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_fork
pub fn __sh_v_fork() -> __ShStore {
    __SH_VARS.with(|s| s.borrow().clone())
}
pub fn __sh_v_restore(sv: __ShStore) {
    __SH_VARS.with(|s| *s.borrow_mut() = sv);
}
// @@sh_rt:endkey

// @@sh_rt:key=vars
/// One stored value: the shell-visible text plus whichever typed payload
/// the renderer chose for the name. `text` reads every payload, so the value
/// type is complete in every program without a dead field.
#[derive(Clone, Default)]
pub struct __ShVal {
    s: String,
    int: Option<i64>,
    words: Option<Vec<Word>>,
    ints: Option<Vec<i64>>,
    assoc: Option<std::collections::BTreeMap<String, String>>,
}
impl __ShVal {
    /// The shell-visible text. A string payload is BORROWED — the store hands
    /// out a `&str` instead of cloning the `String` it owns — while a typed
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
pub struct __ShVar {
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
/// status write, so `$?` is 1 exactly until the next command runs — what bash
/// reports for a failed assignment (`x=1` on a readonly name).
#[derive(Clone)]
pub struct __ShStore {
    vars: std::collections::BTreeMap<String, __ShVar>,
    ro_trip: bool,
    /// set by a REFUSED ASSIGNMENT: bash answers one by unwinding every
    /// enclosing compound command back to the top level (the shell keeps
    /// running, the statement's status is 1). Cleared at the top level, so a
    /// refused `unset` — which bash fails without unwinding — never sets it.
    unwind: bool,
    /// source line of the statement being executed (`__sh_v_at`), which is
    /// what bash prefixes a refused write's diagnostic with
    at_line: u32,
}
pub fn __sh_v_get(name: &str) -> Option<__ShVar> {
    __SH_VARS.with(|s| s.borrow().vars.get(name).cloned())
}

/// Write one value through the store. A readonly name keeps its value and
/// fails the way bash fails (`<name>: readonly variable`, status 1); an
/// exported name re-syncs the process environment so children inherit the
/// new value.
pub fn __sh_v_save(name: &str) -> Option<__ShVar> {
    __sh_v_get(name)
}
pub fn __sh_v_restore_one(name: &str, saved: Option<__ShVar>) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        match saved {
            Some(v) => { s.vars.insert(name.to_string(), v); }
            None => { s.vars.remove(name); }
        }
    });
}

/// `export NAME` — the flag lives in the store, so every later write keeps
/// the child environment in sync.
pub fn __sh_v_export(name: &str) {
    let mut val = None;
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty);
        e.exported = true;
        val = Some(e.val.text().into_owned());
    });
    if let Some(v) = val { std::env::set_var(name, v); }
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_put
pub mod g_vars_put {
use super::*;
pub fn __sh_v_put(name: &str, val: __ShVal) {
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
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_put_ro
pub mod g_vars_put_ro {
use super::*;
pub fn __sh_v_put(name: &str, val: __ShVal) {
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
        __SH_RC.store(1, Ordering::SeqCst);
    }
}
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_unset
pub mod g_vars_unset {
use super::*;
pub fn __sh_v_unset(name: &str) {
    __SH_VARS.with(|s| {
        s.borrow_mut().vars.remove(name);
    });
}
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_unset_ro
pub mod g_vars_unset_ro {
use super::*;
/// `unset NAME` — a readonly name keeps its entry and fails like bash.
pub fn __sh_v_unset(name: &str) {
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
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_ro
pub fn __sh_v_rc_trip() -> bool {
    __SH_VARS.with(|s| std::mem::replace(&mut s.borrow_mut().ro_trip, false))
}

/// A refused assignment unwinds the enclosing compound commands: the body it
/// happened in, then every body around it, up to the top-level statement list.
/// Each emitted body asks this at the end of every statement and leaves itself
/// when it is set; the top level clears it, so the shell carries on with the
/// refused assignment's status — exactly what bash does.
pub fn __sh_v_unwind_pending() -> bool {
    __SH_VARS.with(|s| s.borrow().unwind)
}
pub fn __sh_v_unwind_clear() {
    __SH_VARS.with(|s| s.borrow_mut().unwind = false);
}
/// Re-arm the status trip as the function returns to its caller: bash's
/// function ended on the refused assignment, so the CALL's status is 1 and
/// the caller's own status write reads it from here.
pub fn __sh_v_unwind_trip() {
    __SH_VARS.with(|s| s.borrow_mut().ro_trip = true);
}

/// The diagnostic prefix a shell diagnostic carries: bash prints `$0`, and
/// the emitted program's `$0` is its own argv[0].
pub fn __sh_prog() -> String {
    std::env::args().next().unwrap_or_default()
}
/// Record the source line of the statement whose store write can be refused
/// (`readonly`). Bash's message is `<prog>: line N: <name>: …`; the renderer
/// knows N and hands it here, so no accessor formats a location itself.
pub fn __sh_v_at(line: u32) {
    __SH_VARS.with(|s| s.borrow_mut().at_line = line);
}
pub fn __sh_v_where() -> String {
    let line = __SH_VARS.with(|s| s.borrow().at_line);
    if line == 0 {
        // no source line in the IR for this statement: print the bare prefix
        // rather than a wrong one (a nested statement in the current markup)
        __sh_prog()
    } else {
        format!("{}: line {}", __sh_prog(), line)
    }
}

pub fn __sh_v_mark_readonly(name: &str) {
    __SH_VARS.with(|s| {
        let mut s = s.borrow_mut();
        s.vars.entry(name.to_string()).or_insert_with(__ShVar::empty).readonly = true;
    });
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_i
pub fn __sh_v_i(name: &str) -> i64 {
    match __sh_v_get(name) {
        Some(v) => match v.val.int {
            Some(n) => n,
            None => v.val.text().trim().parse::<i64>().unwrap_or(0),
        },
        None => 0,
    }
}
pub fn __sh_v_set_i(name: &str, v: i64) {
    __sh_v_put(name, __ShVal { int: Some(v), ..__ShVal::default() });
}
/// In-place mutation of an int home: the store materializes the value, runs
/// the body, and writes it back through `__sh_v_put` (readonly/export apply).
pub fn __sh_vw_i<R>(name: &str, f: impl FnOnce(&std::cell::Cell<i64>) -> R) -> R {
    let tmp = std::cell::Cell::new(__sh_v_i(name));
    let r = f(&tmp);
    __sh_v_set_i(name, tmp.get());
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_s
pub fn __sh_v_s(name: &str) -> String {
    match __sh_v_get(name) { Some(v) => v.val.text().into_owned(), None => String::new() }
}
pub fn __sh_v_set_s(name: &str, v: impl Into<String>) {
    __sh_v_put(name, __ShVal { s: v.into(), ..__ShVal::default() });
}
pub fn __sh_vw_s<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<String>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_s(name));
    let r = f(&tmp);
    __sh_v_set_s(name, tmp.into_inner());
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_w
pub fn __sh_v_w(name: &str) -> Vec<Word> {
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
pub fn __sh_v_set_w(name: &str, v: Vec<Word>) {
    __sh_v_put(name, __ShVal { words: Some(v), ..__ShVal::default() });
}
/// One indexed element (`${a[i]}`): the caller has already applied bash's
/// bounds rule, so an out-of-range read is the empty word, never a panic.
pub fn __sh_v_w_at(name: &str, i: usize) -> Word {
    __sh_v_w(name).into_iter().nth(i).unwrap_or_else(|| Word::Owned(String::new()))
}
pub fn __sh_vw_w<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<Vec<Word>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_w(name));
    let r = f(&tmp);
    __sh_v_set_w(name, tmp.into_inner());
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_n
pub fn __sh_v_n(name: &str) -> Vec<i64> {
    match __sh_v_get(name) {
        Some(v) => {
            if let Some(n) = v.val.ints { return n; }
            if let Some(i) = v.val.int { return vec![i]; }
            __sh_v_w(name).iter().map(|w| w.trim().parse::<i64>().unwrap_or(0)).collect()
        }
        None => Vec::new(),
    }
}
pub fn __sh_v_set_n(name: &str, v: Vec<i64>) {
    __sh_v_put(name, __ShVal { ints: Some(v), ..__ShVal::default() });
}
pub fn __sh_v_n_at(name: &str, i: usize) -> i64 {
    __sh_v_n(name).get(i).copied().unwrap_or(0)
}
pub fn __sh_vw_n<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<Vec<i64>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_n(name));
    let r = f(&tmp);
    __sh_v_set_n(name, tmp.into_inner());
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_m
pub fn __sh_v_m(name: &str) -> std::collections::BTreeMap<String, String> {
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
pub fn __sh_v_set_m(name: &str, v: std::collections::BTreeMap<String, String>) {
    __sh_v_put(name, __ShVal { assoc: Some(v), ..__ShVal::default() });
}
pub fn __sh_v_m_get(name: &str, key: &str) -> String {
    __sh_v_m(name).get(key).cloned().unwrap_or_default()
}
pub fn __sh_v_m_set(name: &str, key: &str, val: &str) {
    let mut m = __sh_v_m(name);
    m.insert(key.to_string(), val.to_string());
    __sh_v_set_m(name, m);
}
pub fn __sh_v_m_remove(name: &str, key: &str) {
    let mut m = __sh_v_m(name);
    m.remove(key);
    __sh_v_set_m(name, m);
}
pub fn __sh_v_m_keys(name: &str) -> Vec<Word> {
    __sh_v_m(name).keys().cloned().map(Word::from).collect()
}
pub fn __sh_v_m_values(name: &str) -> Vec<Word> {
    __sh_v_m(name).values().cloned().map(Word::from).collect()
}
pub fn __sh_vw_m<R>(name: &str, f: impl FnOnce(&std::cell::RefCell<std::collections::BTreeMap<String, String>>) -> R) -> R {
    let tmp = std::cell::RefCell::new(__sh_v_m(name));
    let r = f(&tmp);
    __sh_v_set_m(name, tmp.into_inner());
    r
}
// @@sh_rt:endkey

// @@sh_rt:key=vars_len
/// `${#name}`: text length for a scalar, element count for an array or map.
pub fn __sh_v_len(name: &str) -> i64 { use std::convert::TryFrom as _;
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
// @@sh_rt:endkey

// @@sh_rt:key=pipe
pub fn __sh_pipe<W: AsRef<str>>(stages: &[&[W]], input: Option<&[u8]>, sink: Option<&mut Vec<u8>>, line: u32) -> i32 {
    // The emitted program owns the pipeline: every stage is spawned right
    // here and the stages are connected with REAL OS pipes, so nothing is
    // handed back to a shell. SIGPIPE works because the kernel closes the
    // read end — buffering a stage's bytes in a Vec between stages would
    // deadlock `yes | head`.
    if stages.is_empty() { return 0; }
    let mut input = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STDIN_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    if input.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STDIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            input = Some(d);
        }
    }
    let mut sink = sink;
    let want_out = sink.is_some()
        || __SH_OUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some()
        || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
    let last = stages.len() - 1;
    if sink.is_none() && !want_out {
        // the final stage inherits fd 1 raw: flush Rust's buffered stdout
        // BEFORE spawning, so a `print!` written before the pipeline (no
        // trailing newline, so the LineWriter still holds it) reaches fd 1
        // ahead of the child's bytes, exactly as bash interleaves them
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    let mut prev: Option<std::process::ChildStdout> = None;
    // one entry per stage, in stage order — a stage that never STARTED
    // (spawn error) still has one, because bash's PIPESTATUS is one-for-one
    // with the stages whether they ran or not
    let mut statuses: Vec<i32> = vec![0; stages.len()];
    let mut started: Vec<(usize, std::process::Child)> = Vec::new();
    for (i, argv) in stages.iter().enumerate() {
        let Some(prog) = argv.first() else { continue; };
        let mut c = std::process::Command::new(prog.as_ref());
        for a in &argv[1..] { c.arg(a.as_ref()); }
        if i == 0 {
            if input.is_some() {
                c.stdin(std::process::Stdio::piped());
            } else if let Some(p) = &stdin_path {
                // the child must see the REAL device fd (`tty < /dev/pts/5`
                // needs isatty, which a byte pipe lacks)
                if let Ok(f) = std::fs::File::open(p) { c.stdin(std::process::Stdio::from(f)); }
            }
        } else if let Some(p) = prev.take() {
            // the previous stage's write end moves into this child, so our
            // own copy is dropped and the reader sees EOF
            c.stdin(std::process::Stdio::from(p));
        } else {
            // an earlier stage never started: its output is EMPTY, so this
            // one sees EOF — not our own stdin (`nosuch | cat` prints
            // nothing and exits 0, exactly as bash does)
            c.stdin(std::process::Stdio::null());
        }
        if i < last || sink.is_some() || want_out { c.stdout(std::process::Stdio::piped()); }
        match c.spawn() {
            Ok(mut ch) => {
                if i == 0 {
                    if let Some(data) = input.take() {
                        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
                    }
                }
                if i < last { prev = ch.stdout.take(); }
                started.push((i, ch));
            }
            // the stage never ran: classify it, keep going (bash runs the
            // later stages), and leave its status where PIPESTATUS wants it
            Err(e) => { statuses[i] = __sh_spawn_status(prog.as_ref(), &e, line); }
        }
    }
    let mut out = Vec::new();
    if sink.is_some() || want_out {
        // read the tail BEFORE waiting: a stage that keeps writing would
        // block on a full pipe otherwise
        if let Some(mut so) = started.last_mut().and_then(|(_, c)| c.stdout.take()) {
            let _ = std::io::Read::read_to_end(&mut so, &mut out);
        }
    }
    for (pos, ch) in &mut started {
        if let Ok(s) = ch.wait() { statuses[*pos] = __sh_status(s); }
    }
    {
        // ONE method call on the cell, not a named guard: the state store is
        // a single mutex, so a guard bound to a `let` and then used across
        // other statements would be a guard whose scope owns the whole lock
        // (`let mut ps = …lock()…` also cannot move a Vec field out of it).
        __SH_PIPESTATUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend_from_slice(&statuses);
    }
    if !out.is_empty() {
        let mut used = false;
        if let Some(b) = sink.as_mut() { b.extend_from_slice(&out); used = true; }
        if !used {
            __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        }
        if !used {
            if let Some(b) = __SH_OUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    statuses.last().copied().unwrap_or(0)
}
// @@sh_rt:endkey

// @@sh_rt:key=stage
pub fn __sh_stage<W: AsRef<str>>(argv: &[W], input: Option<&[u8]>, in_path: Option<&str>, out_path: Option<&str>, append: bool, line: u32) -> i32 {
    let Some(prog) = argv.first() else { return 1; };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    if let Some(p) = in_path {
        if let Ok(f) = std::fs::File::open(p) { c.stdin(std::process::Stdio::from(f)); }
    } else if input.is_some() {
        c.stdin(std::process::Stdio::piped());
    }
    if let Some(p) = out_path {
        let f = if append {
            std::fs::OpenOptions::new().append(true).create(true).open(p)
        } else {
            std::fs::File::create(p)
        };
        if let Ok(f) = f { c.stdout(std::process::Stdio::from(f)); }
    } else {
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    let mut ch = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return __sh_spawn_status(prog.as_ref(), &e, line),
    };
    if in_path.is_none() {
        if let Some(d) = input {
            if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, d); }
        }
    }
    ch.wait().map_or(1, __sh_status)
}
// @@sh_rt:endkey

// @@sh_rt:key=status
/// The bash number for a finished child: its exit code, or `128 + signal`
/// when a signal killed it (`kill -TERM $$` in a stage is 143, not 1).
pub fn __sh_status(exit: std::process::ExitStatus) -> i32 {
    if let Some(c) = exit.code() { return c; }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(s) = exit.signal() { return 128 + s; }
    }
    1
}
/// The bash classification of a spawn that never started: 127 when the
/// command was not found, 126 when it exists but cannot be executed, 1 for
/// any other failure — plus the diagnostic bash prints for it, which names
/// the source line the statement came from (`line` is 0 when the IR carried
/// no line, and the prefix then omits it rather than printing a wrong one).
pub fn __sh_spawn_status(prog: &str, err: &std::io::Error, line: u32) -> i32 {
    use std::io::ErrorKind;
    // bash separates the two NotFound cases: a bare name is looked up on
    // PATH and reported as "command not found", a path (`./x`) is opened
    // and reported with the system's wording.
    // the three bash wordings are BORROWED constants, not allocations: the
    // message is only ever printed
    let what: std::borrow::Cow<'_, str> = match err.kind() {
        ErrorKind::NotFound if prog.contains('/') => "No such file or directory".into(),
        ErrorKind::NotFound => "command not found".into(),
        ErrorKind::PermissionDenied => "Permission denied".into(),
        _ => err.to_string().into(),
    };
    let who = std::env::args().next().unwrap_or_default();
    if line > 0 {
        eprintln!("{who}: line {line}: {prog}: {what}");
    } else {
        eprintln!("{who}: {prog}: {what}");
    }
    match err.kind() {
        ErrorKind::NotFound => 127,
        ErrorKind::PermissionDenied => 126,
        _ => 1,
    }
}
/// Record the statuses of the command that just ran. Bash gives PIPESTATUS
/// one entry per pipeline stage and exactly one for a simple command, so
/// this REPLACES the recorded list rather than appending to it.
pub fn __sh_set_pipestatus(rs: &[i32]) {
    // ONE expression, no named guard: the state store is a single mutex, so a
    // guard bound to a `let` and then read field-by-field would be a guard
    // whose scope owns the whole lock (and a move out of its `pipestatus`).
    *__SH_PIPESTATUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = rs.to_vec();
}
/// `PIPESTATUS` as a word list. It is runtime state, not a shell variable:
/// reading it must not drag in the variable store (a program whose only
/// variable-shaped state is PIPESTATUS has no store at all).
pub fn __sh_ps_words() -> Vec<Word> {
    __SH_PIPESTATUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().map(|n| Word::Owned(n.to_string())).collect()
}
/// `PIPESTATUS[i]` — bash's bounds rule: an index outside the list reads 0
/// (the list is never empty for a program that reads it, and a negative
/// index is out of range, not a from-the-end read).
pub fn __sh_ps_at(i: i64) -> i64 {
    // out of range reads 0 (bash's rule: a negative index is not a
    // from-the-end read), and the guard never leaves this expression — the
    // state store is ONE mutex. `TryFrom`, not `as`: a cast would truncate on
    // a 32-bit target and wrap the sign here.
    use std::convert::TryFrom as _;
    match __SH_PIPESTATUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(usize::try_from(i).unwrap_or(usize::MAX)) {
        Some(n) => i64::from(*n),
        None => 0,
    }
}
/// [`__sh_ps_at`] in the store's word currency, for the readers that hand a
/// `Word` on (`${PIPESTATUS[0]}` in a word list).
pub fn __sh_ps_word(i: i64) -> Word {
    Word::Owned(__sh_ps_at(i).to_string())
}
// @@sh_rt:endkey

// @@sh_rt:key=ps
pub fn __sh_ps_fifo() -> String {
    // UNIQUE per call: two process substitutions in one program must never
    // share a path (the second would unlink the first), and two programs
    // running at once must not collide either.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir();
    let mut n: u32 = 0;
    loop {
        let p = base.join(format!("sh2_ps_{}_{}_{}", std::process::id(), stamp, n));
        // a child that inherits fd 1 must not overtake buffered stdout
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let ok = std::process::Command::new("mkfifo")
            .arg(&p)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok { return p.to_string_lossy().into_owned(); }
        n += 1;
        if n > 100 { return p.to_string_lossy().into_owned(); }
    }
}
pub fn __sh_ps_spawn<W: AsRef<str>>(argv: &[W], stdin_path: Option<&str>) -> Result<std::process::Child, i32> {
    let Some(prog) = argv.first() else { return Err(1); };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    let want_out = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.is_some()
        || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if let Some(p) = stdin_path {
        let f = std::fs::File::open(p).map_err(|_| 1)?;
        c.stdin(std::process::Stdio::from(f));
    }
    // A consumer that never started is a STATUS, not an empty `Option`: the
    // caller reports 127/126 exactly as a plain command would.
    c.spawn().map_err(|e| __sh_spawn_status(prog.as_ref(), &e, 0))
}
pub fn __sh_ps_wait(ch: Result<std::process::Child, i32>) -> i32 {
    let Ok(mut ch) = ch else { return ch.err().unwrap_or(1); };
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() { let _ = std::io::Read::read_to_end(&mut so, &mut out); }
    let rc = ch.wait().map_or(1, __sh_status);
    if !out.is_empty() {
        let mut used = false;
        __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        if !used {
            if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=spawn
pub fn __sh_spawn(cmd: &str, input: Option<&[u8]>, line: u32) -> i32 {
    // a shell-out inside a native stage inherits the stage's stdin
    // (`echo x | grep -f <(…)` — the grep reads the echo's buffer)
    let mut input = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STDIN_PATH.lock().unwrap().clone();
    if input.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STDIN.lock().unwrap().take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            input = Some(d);
        }
    }
    let want_out = __SH_OUT.lock().unwrap().is_some() || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    if !want_out {
        // the child inherits fd 1 raw — flush Rust's buffered stdout
        // first so prints BEFORE the child hit the pipe first
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if input.is_none() {
        if let Some(p) = &stdin_path {
            // the child must see the REAL device fd (`tty < /dev/pts/5`
            // needs isatty, which a byte pipe lacks)
            if let Ok(f) = std::fs::File::open(p) {
                c.stdin(std::process::Stdio::from(f));
            }
        }
    }
    if input.is_some() { c.stdin(std::process::Stdio::piped()); }
    let mut ch = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return __sh_spawn_status("bash", &e, line),
    };
    if let Some(data) = input {
        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
    }
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    let rc = ch.wait().map_or(1, __sh_status);
    if !out.is_empty() {
        let mut used = false;
        __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        if !used {
            if let Some(b) = __SH_OUT.lock().unwrap().as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=run
pub fn __sh_run(cmd: &str, line: u32) -> i32 {
    let rc = __sh_spawn(cmd, None, line);
    // a simple command's PIPESTATUS is exactly its own status
    __sh_set_pipestatus(&[rc]);
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=exec
/// The ONE direct-exec primitive. Every site the renderer can spell as an argv
/// — a static word list, `cat f.txt &`, a `2>&1` on an external command —
/// spawns the program the script actually names, through `Command`/`Stdio`,
/// and never a `bash -c` shell string. It carries what the shell-out carried:
/// a stdin buffer (`<<<`, a pipeline stage), bash's 127/126 diagnostic naming
/// the source line, the redirect sink `__SH_OUTFILE_TL`/`__SH_OUT` honours,
/// and `merge_err` for `2>&1` — a REAL dup of the child's fd 1, so the two
/// streams interleave in write order instead of being concatenated.
pub fn __sh_exec<W: AsRef<str>>(argv: &[W], input: Option<&[u8]>, merge_err: bool, line: u32) -> i32 {
    let Some(prog) = argv.first() else { return 0 };
    let prog = prog.as_ref();
    // a shell-out inside a native stage inherits the stage's stdin
    let mut want_in = input.map(<[u8]>::to_vec);
    let stdin_path = __SH_STDIN_PATH.lock().unwrap().clone();
    if want_in.is_none() && stdin_path.is_none() {
        if let Some(mut r) = __SH_STDIN.lock().unwrap().take() {
            let mut d = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut d);
            want_in = Some(d);
        }
    }
    let want_out = __SH_OUT.lock().unwrap().is_some() || __SH_OUTFILE_TL.with(|v| v.borrow().is_some());
    let mut c = std::process::Command::new(prog);
    for a in &argv[1..] { c.arg(a.as_ref()); }
    if !want_out {
        // the child inherits fd 1 raw — flush Rust's buffered stdout first so
        // a `print!` written before it reaches fd 1 ahead of the child's bytes
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    if want_out { c.stdout(std::process::Stdio::piped()); }
    if want_in.is_none() {
        if let Some(p) = &stdin_path {
            // the child must see the REAL device fd (`tty < /dev/pts/5`)
            if let Ok(f) = std::fs::File::open(p) {
                c.stdin(std::process::Stdio::from(f));
            }
        }
    }
    if want_in.is_some() { c.stdin(std::process::Stdio::piped()); }
    // `2>&1`: the child's fd 2 must be the SAME sink as its fd 1. Capturing
    // uses one socket for both (so the bytes keep write order); inherited
    // stdout duplicates our own fd 1 onto the child's fd 2.
    let mut merged: Option<std::os::unix::net::UnixStream> = None;
    // unix dups one sink into both fds, so no separate stderr pipe exists
    #[cfg(unix)]
    let err_piped = false;
    #[cfg(not(unix))]
    let mut err_piped = false;
    if merge_err {
        #[cfg(unix)]
        {
            if want_out {
                if let Ok((a, b)) = std::os::unix::net::UnixStream::pair() {
                    if let Ok(a2) = a.try_clone() {
                        // `Stdio` takes the pipeline as an fd; both ends go to
                        // the child, so its fd 1 and fd 2 are the SAME pipe
                        c.stdout(std::process::Stdio::from(std::os::fd::OwnedFd::from(a)));
                        c.stderr(std::process::Stdio::from(std::os::fd::OwnedFd::from(a2)));
                        merged = Some(b);
                    }
                }
            } else {
                use std::os::fd::AsFd as _;
                if let Ok(fd) = std::io::stdout().as_fd().try_clone_to_owned() {
                    c.stderr(std::process::Stdio::from(fd));
                }
            }
        }
        #[cfg(not(unix))]
        {
            // no dup here: two pipes, stderr's bytes appended after stdout's
            // (the write order of the two streams is only exact on unix)
            c.stderr(std::process::Stdio::piped());
            err_piped = true;
        }
    }
    let mut ch = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return __sh_spawn_status(prog, &e, line),
    };
    if let Some(data) = want_in {
        if let Some(mut si) = ch.stdin.take() { let _ = std::io::Write::write_all(&mut si, &data); }
    }
    let mut out = Vec::new();
    if let Some(mut m) = merged.take() {
        let _ = std::io::Read::read_to_end(&mut m, &mut out);
    } else if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    if err_piped {
        if let Some(mut se) = ch.stderr.take() {
            let mut e = Vec::new();
            let _ = std::io::Read::read_to_end(&mut se, &mut e);
            out.extend_from_slice(&e);
        }
    }
    let rc = ch.wait().map_or(1, __sh_status);
    if !out.is_empty() {
        let mut used = false;
        __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, &out); used = true; } });
        if !used {
            if let Some(b) = __SH_OUT.lock().unwrap().as_mut() {
                b.extend_from_slice(&out);
            } else {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), &out);
            }
        }
    }
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=run_argv
pub fn __sh_run_argv<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let rc = __sh_exec(argv, None, false, line);
    // a simple command's PIPESTATUS is exactly its own status
    __sh_set_pipestatus(&[rc]);
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=run_argv_err
/// `cmd 2>&1` — the same direct exec with the child's stderr pointed at its
/// own stdout (`__sh_exec`'s `merge_err`), not a `2>&1` suffix on a shell
/// string.
pub fn __sh_run_argv_err<W: AsRef<str>>(argv: &[W], line: u32) -> i32 {
    let rc = __sh_exec(argv, None, true, line);
    __sh_set_pipestatus(&[rc]);
    rc
}
// @@sh_rt:endkey

// @@sh_rt:key=trap_fn
pub fn __sh_trap_fn(f: impl FnMut() + Send + 'static) {
    __SH_TRAPS.lock().unwrap().push(Box::new(f));
}
// @@sh_rt:endkey

// @@sh_rt:key=run_traps
pub fn __sh_run_traps() {
    let mut hs = std::mem::take(&mut *__SH_TRAPS.lock().unwrap());
    // a lowered handler runs IN this shell: it reads and writes the same
    // store, exactly where bash runs the trap
    for h in &mut hs {
        h();
    }
}
// @@sh_rt:endkey


// @@sh_rt:key=readline
pub fn __sh_readline() -> (String, bool) {
    let mut buf: Vec<u8> = Vec::new();
    let mut one = [0u8; 1];
    let mut any = false;
    let src: Box<dyn std::io::Read + Send> = match __SH_STDIN.lock().unwrap().take() {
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
    *__SH_STDIN.lock().unwrap() = Some(r);
    (String::from_utf8_lossy(&buf).into_owned(), any)
}
// @@sh_rt:endkey

// @@sh_rt:key=read_fields
pub fn __sh_read_fields<'a>(line: &'a str, ifs: &str, n: usize) -> Vec<&'a str> {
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
// @@sh_rt:endkey

// @@sh_rt:key=ifs
/// The field separator a split uses, read at RUN time as bash does.
///
/// An UNSET `IFS` means the default three whitespace characters; an EMPTY one
/// disables word splitting entirely (the split helpers already return the word
/// unchanged for an empty separator); anything else (a script's `IFS=:`) is the
/// separator set. `IFS` is on the promotion poison list, so it is always the
/// store's entry and this read can never be shadowed by a `let`.
pub fn __sh_ifs() -> std::borrow::Cow<'static, str> {
    // a BORROWED default: the unset case allocates nothing at all, and the
    // call sites take `&__sh_ifs()` as the `&str` they need
    if __sh_v_get("IFS").is_some() {
        std::borrow::Cow::Owned(__sh_v_s("IFS"))
    } else {
        std::borrow::Cow::Borrowed(" \t\n")
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=split_ifs
pub fn __sh_split_ifs(s: &str, ifs: &str) -> Vec<Word> {
    if ifs.is_empty() { return vec![Word::Owned(s.to_string())]; }
    let ws = ifs.chars().all(|c| c == ' ' || c == '\t' || c == '\n');
    let ch: Vec<char> = s.chars().collect();
    let is_sep = |c: char| ifs.contains(c);
    let mut out = Vec::new();
    let mut i = 0;
    while i < ch.len() && is_sep(ch[i]) { i += 1; }
    while i < ch.len() {
        let start = i;
        while i < ch.len() && !is_sep(ch[i]) { i += 1; }
        out.push(Word::Owned(ch[start..i].iter().collect()));
        if i >= ch.len() { break; }
        i += 1;
        if ws { while i < ch.len() && is_sep(ch[i]) { i += 1; } }
    }
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=globlike
pub fn __sh_glob_like(s: &str) -> bool {
    let ch: Vec<char> = s.chars().collect();
    for i in 0..ch.len() {
        if matches!(ch[i], '*' | '?' | '[') { return true; }
        if matches!(ch[i], '!' | '@' | '+' | '?') && i + 1 < ch.len() && ch[i + 1] == '(' {
            return true;
        }
    }
    false
}
// @@sh_rt:endkey

// @@sh_rt:key=fnmatch
pub fn __sh_fnmatch(pat: &str, s: &str) -> bool {
    // bash's pattern matcher treats the pattern as a C string — a NUL
    // truncates it (so `*$'\x00'*` is effectively just `*` and always
    // matches)
    fn m(p: &[char], t: &[char]) -> bool {
        if p.is_empty() { return t.is_empty(); }
        match p[0] {
            '*' => {
                for i in 0..=t.len() { if m(&p[1..], &t[i..]) { return true; } }
                false
            }
            '?' => !t.is_empty() && m(&p[1..], &t[1..]),
            '[' => {
                if t.is_empty() { return false; }
                let mut j = 1;
                let neg = j < p.len() && (p[j] == '!' || p[j] == '^');
                if neg { j += 1; }
                let mut matched = false;
                let mut first = true;
                while j < p.len() && (p[j] != ']' || first) {
                    first = false;
                    if j + 2 < p.len() && p[j + 1] == '-' && p[j + 2] != ']' {
                        if t[0] >= p[j] && t[0] <= p[j + 2] { matched = true; }
                        j += 3;
                    } else {
                        if t[0] == p[j] { matched = true; }
                        j += 1;
                    }
                }
                if j < p.len() && p[j] == ']' { j += 1; }
                matched != neg && m(&p[j..], &t[1..])
            }
            '\\' => p.len() > 1 && !t.is_empty() && t[0] == p[1] && m(&p[2..], &t[1..]),
            c if (c == '@' || c == '?' || c == '*' || c == '+' || c == '!')
                && p.len() > 1 && p[1] == '(' => {
                // extglob: parse the group's alternatives
                let mut depth = 1;
                let mut j = 2;
                let mut alts: Vec<Vec<char>> = Vec::new();
                let mut cur: Vec<char> = Vec::new();
                while j < p.len() && depth > 0 {
                    match p[j] {
                        '(' => { depth += 1; cur.push(p[j]); }
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                alts.push(cur.clone());
                            } else { cur.push(p[j]); }
                        }
                        '|' if depth == 1 => { alts.push(std::mem::take(&mut cur)); }
                        ch => cur.push(ch),
                    }
                    j += 1;
                }
                if depth != 0 { return false; }
                let rest = &p[j..];
                match c {
                    '@' => {
                        for a in &alts {
                            let mut joined = a.clone();
                            joined.extend_from_slice(rest);
                            if m(&joined, t) { return true; }
                        }
                        false
                    }
                    '?' => {
                        if m(rest, t) { return true; }
                        for a in &alts {
                            let mut joined = a.clone();
                            joined.extend_from_slice(rest);
                            if m(&joined, t) { return true; }
                        }
                        false
                    }
                    '*' => {
                        // *(alts)rest  =  rest  |  a ++ *(alts)rest  (some alt a)
                        if m(rest, t) { return true; }
                        for a in &alts {
                            for i in 1..=t.len() {
                                if m(a, &t[..i]) && m(p, &t[i..]) { return true; }
                            }
                        }
                        false
                    }
                    '+' => {
                        // +(alts)rest  =  a ++ *(alts)rest  (at least one alt a)
                        for a in &alts {
                            for i in 1..=t.len() {
                                if m(a, &t[..i]) && m(p, &t[i..]) { return true; }
                            }
                        }
                        false
                    }
                    _ => {
                        // !(alts)rest: t = t1 ++ t2 with t2 matching rest
                        // and t1 matching NO alternative
                        for i in 0..=t.len() {
                            if m(rest, &t[i..]) {
                                let mut ok = true;
                                for a in &alts {
                                    if m(a, &t[..i]) { ok = false; break; }
                                }
                                if ok { return true; }
                            }
                        }
                        false
                    }
                }
            }
            c => !t.is_empty() && t[0] == c && m(&p[1..], &t[1..]),
        }
    }
    let pat = pat.split('\0').next().unwrap_or(pat);
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    m(&p, &t)
}
// @@sh_rt:endkey

// @@sh_rt:key=strippre
pub fn __sh_strippre(s: &str, pat: &str, greedy: bool) -> String {
    let ch: Vec<char> = s.chars().collect();
    if greedy {
        let mut l = ch.len();
        loop {
            let pre: String = ch[..l].iter().collect();
            if __sh_fnmatch(pat, &pre) { return ch[l..].iter().collect(); }
            if l == 0 { break; }
            l -= 1;
        }
    } else {
        let mut l = 0;
        while l <= ch.len() {
            let pre: String = ch[..l].iter().collect();
            if __sh_fnmatch(pat, &pre) { return ch[l..].iter().collect(); }
            l += 1;
        }
    }
    s.to_string()
}
// @@sh_rt:endkey

// @@sh_rt:key=stripsuf
pub fn __sh_stripsuf(s: &str, pat: &str, greedy: bool) -> String {
    let ch: Vec<char> = s.chars().collect();
    if greedy {
        // longest suffix = smallest prefix index
        let mut l = 0;
        while l <= ch.len() {
            let suf: String = ch[l..].iter().collect();
            if __sh_fnmatch(pat, &suf) { return ch[..l].iter().collect(); }
            l += 1;
        }
    } else {
        let mut l = ch.len();
        loop {
            let suf: String = ch[l..].iter().collect();
            if __sh_fnmatch(pat, &suf) { return ch[..l].iter().collect(); }
            if l == 0 { break; }
            l -= 1;
        }
    }
    s.to_string()
}
// @@sh_rt:endkey

// @@sh_rt:key=replace
pub fn __sh_replace(s: &str, pat0: &str, repl: &str, all: bool) -> String {
    let anchored_s = pat0.starts_with('#');
    let anchored_e = pat0.starts_with('%');
    let pat = pat0.trim_start_matches('#').trim_start_matches('%');
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut done = false;
    while i <= ch.len() {
        if anchored_s && i > 0 { break; }
        let mut matched: Option<usize> = None;
        let mut end = i;
        while end <= ch.len() {
            let sub: String = ch[i..end].iter().collect();
            if __sh_fnmatch(pat, &sub) { matched = Some(end); break; }
            end += 1;
        }
        if let Some(e) = matched {
            if anchored_e && e != ch.len() { matched = None; }
        }
        if let Some(e) = matched {
            out.push_str(repl);
            i = e;
            done = true;
            if !all {
                out.extend(ch[i..].iter());
                break;
            }
            if i >= ch.len() { break; }
        } else {
            if i < ch.len() { out.push(ch[i]); }
            i += 1;
            if anchored_s { break; }
        }
    }
    if done { out } else { s.to_string() }
}
// @@sh_rt:endkey

// @@sh_rt:key=substr
pub fn __sh_substr(s: &str, off: i64, len: i64) -> String {
    let ch: Vec<char> = s.chars().collect();
    let n = __sh_i64(ch.len());
    let mut o = if off < 0 { n + off } else { off };
    if o < 0 { o = 0; }
    if o > n { return String::new(); }
    let mut l = if len == i64::MIN { n - o } else if len < 0 { n + len - o } else { len };
    if l < 0 { l = 0; }
    if o + l > n { l = n - o; }
    ch[o as usize..(o + l) as usize].iter().collect()
}
// @@sh_rt:endkey

// @@sh_rt:key=case
pub fn __sh_case(s: &str, mode: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    match mode {
        "^^" => { for c in ch { for u in c.to_uppercase() { out.push(u); } } }
        ",," => { for c in ch { for l in c.to_lowercase() { out.push(l); } } }
        "^" => {
            let mut it = ch.into_iter();
            if let Some(c) = it.next() { for u in c.to_uppercase() { out.push(u); } }
            for c in it { out.push(c); }
        }
        "," => {
            let mut it = ch.into_iter();
            if let Some(c) = it.next() { for l in c.to_lowercase() { out.push(l); } }
            for c in it { out.push(c); }
        }
        _ => out = s.to_string(),
    }
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=len
pub fn __sh_len(s: &str) -> i64 {
    i64::try_from(s.chars().count()).unwrap_or(i64::MAX)
}
// @@sh_rt:endkey

// @@sh_rt:key=int_len
pub fn __sh_int_len(n: i64) -> i64 {
    // bash's `${#n}` for a numeric home is the character count of its
    // decimal text: the digits of `|n|`, plus the sign when it is negative.
    // Kept in i64 end to end — nothing is formatted and no usize cast is
    // needed.
    let mut v = n.unsigned_abs();
    let mut digits = 1i64;
    while v >= 10 {
        v /= 10;
        digits += 1;
    }
    if n < 0 { digits + 1 } else { digits }
}
// @@sh_rt:endkey

// @@sh_rt:key=basename
pub fn __sh_basename(s: &str) -> String {
    match s.rfind('/') { Some(i) => s[i + 1..].to_string(), None => s.to_string() }
}
// @@sh_rt:endkey

// @@sh_rt:key=dirname
pub fn __sh_dirname(s: &str) -> String {
    match s.rfind('/') {
        Some(i) if i > 0 => s[..i].to_string(),
        Some(_) => "/".to_string(),
        None => ".".to_string(),
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=env
pub fn __sh_env(n: &str) -> String {
    std::env::var(n).unwrap_or_default()
}
// @@sh_rt:endkey

// @@sh_rt:key=arg
pub fn __sh_arg(i: usize) -> String {
    __SH_ARGV.lock().unwrap().get(i).cloned().unwrap_or_default()
}
// @@sh_rt:endkey

// @@sh_rt:key=glob
pub fn __sh_glob(pat: &str) -> Vec<Word> {
    let cmd = format!("printf '%s\\n' {}", pat);
    let out = __sh_cap_bytes(&cmd, None);
    let s = String::from_utf8_lossy(&out);
    let v: Vec<Word> = s.lines().map(|x| Word::Owned(x.to_string())).collect();
    if v.is_empty() { vec![Word::Owned(pat.to_string())] } else { v }
}
// @@sh_rt:endkey

// @@sh_rt:key=brace
pub fn __sh_brace(pre: &str, groups: &[&[&str]], seps: &[&str], suf: &str) -> Vec<Word> {
    let mut out: Vec<Word> = vec![Word::Owned(pre.to_string())];
    for (gi, g) in groups.iter().enumerate() {
        let mut next = Vec::new();
        for o in &out {
            for item in *g {
                next.push(Word::Owned(format!("{}{}", o, item)));
            }
        }
        out = next;
        if gi + 1 < groups.len() && gi < seps.len() {
            let sep = seps[gi];
            if !sep.is_empty() {
                for o in out.iter_mut() {
                    o.to_mut().push_str(sep);
                }
            }
        }
    }
    for o in out.iter_mut() {
        o.to_mut().push_str(suf);
    }
    out
}
// @@sh_rt:endkey

// @@sh_rt:key=sleep
pub fn __sh_sleep(s: &str) {
    let f: f64 = s.trim().parse().unwrap_or(0.0);
    std::thread::sleep(std::time::Duration::from_secs_f64(f.max(0.0)));
}
// @@sh_rt:endkey

// @@sh_rt:key=rand
pub fn __sh_rand() -> String {
    String::from_utf8_lossy(&__sh_cap_bytes("echo $RANDOM", None)).trim().to_string()
}
// @@sh_rt:endkey

// @@sh_rt:key=mtime
pub fn __sh_mtime(s: &str) -> i64 {
    std::fs::metadata(s).and_then(|m| m.modified()).map(|t| {
        t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
    }).unwrap_or(0)
}
// @@sh_rt:endkey

// @@sh_rt:key=fmode
pub fn __sh_fmode(s: &str, bits: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(s).map(|m| (m.mode() & bits) == bits).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=fowner
pub fn __sh_fowner(s: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let uid = std::process::Command::new("id").arg("-u").output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    std::fs::metadata(s).map(|m| m.uid().to_string() == uid).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=fgroup
pub fn __sh_fgroup(s: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let gid = std::process::Command::new("id").arg("-g").output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    std::fs::metadata(s).map(|m| m.gid().to_string() == gid).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=fnewer
pub fn __sh_fnewer(s: &str) -> bool {
    // -N: modified after last read — approximate with mtime > atime
    std::fs::metadata(s).map(|m| {
        m.modified().and_then(|mt| m.accessed().map(|at| mt > at)).unwrap_or(false)
    }).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=samefile
pub fn __sh_samefile(a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=grepmatches
pub fn __sh_grepmatches(text: &str, pat: &str, flags: &str) -> (String, i32) {
    let mut opts = String::from("-o");
    if flags.contains('i') { opts.push('i'); }
    if flags.contains('E') { opts.push('E'); }
    let cmd = format!("printf '%s' \"$1\" | grep {opts} \"$2\"");
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(&cmd).arg("sh").arg(text).arg(pat);
    c.stdout(std::process::Stdio::piped());
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let Ok(mut ch) = c.spawn() else { return (String::new(), 1) };
    let mut out = Vec::new();
    if let Some(mut so) = ch.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut so, &mut out);
    }
    let rc = ch.wait().map_or(1, |s| s.code().unwrap_or(1));
    let mut s = String::from_utf8_lossy(&out).into_owned();
    while s.ends_with('\n') { s.pop(); }
    (s, rc)
}
// @@sh_rt:endkey

// @@sh_rt:key=regex
pub fn __sh_regex(text: &str, pat: &str, flags: &str) -> bool {
    let cmd = if flags.contains('i') {
        "shopt -s nocasematch; [[ $1 =~ $2 ]]"
    } else {
        "[[ $1 =~ $2 ]]"
    };
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd).arg("sh").arg(text).arg(pat);
    let _ = std::io::Write::flush(&mut std::io::stdout());
    c.status().map(|s| s.success()).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=re_ere
pub fn __sh_re_ere(text: &str, pat: &str, ci: bool) -> bool {
    // Native ERE matcher for the subset `ere_supported` accepts: no child
    // shell, no dependency (`regex` is not in the generated program's
    // manifest, and this backend must not add one). Backtracking over a
    // parsed tree; `?`/`*`/`+` are `Rep` with min/max, `|` is `Alt`.
    enum N {
        Chr(char),
        Any,
        Cls(bool, Vec<(char, char)>),
        Bol,
        Eol,
        Rep(Box<N>, usize, usize),
        Cat(Vec<N>),
        Alt(Vec<N>),
    }

    fn cls(p: &[char], i: &mut usize) -> N {
        let mut neg = false;
        if *i < p.len() && p[*i] == '^' { neg = true; *i += 1; }
        let mut rs: Vec<(char, char)> = Vec::new();
        let mut first = true;
        while *i < p.len() {
            let c = p[*i];
            if c == ']' && !first { *i += 1; break; }
            first = false;
            let lo = if c == '\\' && *i + 1 < p.len() { *i += 1; p[*i] } else { c };
            *i += 1;
            if *i + 1 < p.len() && p[*i] == '-' && p[*i + 1] != ']' {
                *i += 1;
                let hi = p[*i];
                *i += 1;
                rs.push((lo, hi));
            } else {
                rs.push((lo, lo));
            }
        }
        N::Cls(neg, rs)
    }

    fn seq(p: &[char], i: &mut usize) -> N {
        let mut v: Vec<N> = Vec::new();
        while *i < p.len() {
            let c = p[*i];
            if c == ')' || c == '|' { break; }
            *i += 1;
            let atom = match c {
                '(' => {
                    let inner = alt(p, i);
                    if *i < p.len() && p[*i] == ')' { *i += 1; }
                    inner
                }
                '^' => N::Bol,
                '$' => N::Eol,
                '.' => N::Any,
                '[' => cls(p, i),
                '\\' => {
                    let mut ch = '\\';
                    if *i < p.len() { ch = p[*i]; *i += 1; }
                    N::Chr(ch)
                }
                _ => N::Chr(c),
            };
            let mut node = atom;
            while *i < p.len() {
                match p[*i] {
                    '*' => { *i += 1; node = N::Rep(Box::new(node), 0, usize::MAX); }
                    '+' => { *i += 1; node = N::Rep(Box::new(node), 1, usize::MAX); }
                    '?' => { *i += 1; node = N::Rep(Box::new(node), 0, 1); }
                    _ => break,
                }
            }
            v.push(node);
        }
        N::Cat(v)
    }

    fn alt(p: &[char], i: &mut usize) -> N {
        let mut v = vec![seq(p, i)];
        while *i < p.len() && p[*i] == '|' {
            *i += 1;
            v.push(seq(p, i));
        }
        if v.len() == 1 { v.pop().unwrap_or(N::Cat(Vec::new())) } else { N::Alt(v) }
    }

    fn cat(v: &[N], t: &[char], i: usize, k: &mut dyn FnMut(usize) -> bool) -> bool {
        let Some((head, rest)) = v.split_first() else { return k(i); };
        m(head, t, i, &mut |after| cat(rest, t, after, &mut *k))
    }

    fn m(n: &N, t: &[char], i: usize, k: &mut dyn FnMut(usize) -> bool) -> bool {
        match n {
            N::Chr(ch) => i < t.len() && t[i] == *ch && k(i + 1),
            N::Any => i < t.len() && k(i + 1),
            N::Bol => i == 0 && k(i),
            N::Eol => i == t.len() && k(i),
            N::Cls(neg, rs) => {
                if i >= t.len() { return false; }
                let ch = t[i];
                let mut hit = false;
                for (lo, hi) in rs {
                    if ch >= *lo && ch <= *hi { hit = true; }
                }
                (hit != *neg) && k(i + 1)
            }
            N::Cat(seq) => cat(seq, t, i, k),
            N::Alt(seq) => {
                for alt in seq {
                    if m(alt, t, i, &mut *k) { return true; }
                }
                false
            }
            N::Rep(inner, min, max) => {
                let mut pos = vec![i];
                let mut cur = i;
                while pos.len() - 1 < *max {
                    let mut next: Option<usize> = None;
                    m(inner, t, cur, &mut |after| {
                        if after > cur && next.is_none() { next = Some(after); }
                        false
                    });
                    match next {
                        Some(step) => { pos.push(step); cur = step; }
                        None => break,
                    }
                }
                let mut at = pos.len() - 1;
                loop {
                    if at < *min { return false; }
                    if k(pos[at]) { return true; }
                    if at == 0 { return false; }
                    at -= 1;
                }
            }
        }
    }

    let p: Vec<char> = if ci {
        pat.chars().flat_map(char::to_lowercase).collect()
    } else {
        pat.chars().collect()
    };
    let t: Vec<char> = if ci {
        text.chars().flat_map(char::to_lowercase).collect()
    } else {
        text.chars().collect()
    };
    let mut i = 0usize;
    let re = alt(&p, &mut i);
    // bash's `=~` is an unanchored search: try every start position.
    for s in 0..=t.len() {
        if m(&re, &t, s, &mut |_| true) { return true; }
    }
    false
}
// @@sh_rt:endkey

// @@sh_rt:key=wait_all
pub fn __sh_wait_all() {
    let hs = std::mem::take(&mut *__SH_BG.lock().unwrap());
    for (_, mut h) in hs { let _ = h.wait(); }
    let ths = std::mem::take(&mut *__SH_BGTHREADS.lock().unwrap());
    for th in ths { let _ = th.join(); }
}
// @@sh_rt:endkey

// @@sh_rt:key=exit
/// `exit N`: flush the program's own buffered stdout, then leave the process.
///
/// bash has already written its own bytes when it exits, and the emitted
/// program's last `print!` may still sit in Rust's line buffer, so this flush
/// is the ordering rule applied to the exit path (the same rule every spawn
/// site follows). The `i32` return type is deliberate: `std::process::exit`
/// diverges, and a divergent statement would make the rest of the emitted
/// `fn main` — the epilogue that runs traps and stores `$?` — `unreachable_code`
/// under the gate's `-D warnings`. Spelled through a call that *types* as
/// `i32`, `exit` can appear anywhere in a statement list and the compiler
/// checks what it checked before.
pub fn __sh_exit(code: i32) -> i32 {
    let _ = std::io::Write::flush(&mut std::io::stdout());
    std::process::exit(code)
}
// @@sh_rt:endkey

// @@sh_rt:key=bg_argv
/// `cmd &` for a program the renderer can name: a real child of the program
/// itself, no shell string in between (the pid/`wait` bookkeeping is the
/// same as [`__sh_bg`]'s).
pub fn __sh_bg_argv<W: AsRef<str>>(argv: &[W]) {
    let Some(prog) = argv.first() else { return };
    let mut c = std::process::Command::new(prog.as_ref());
    for a in &argv[1..] { c.arg(a.as_ref()); }
    // The child inherits fd 1 raw and may write while this program still
    // holds buffered stdout, so a `printf 'x'` (no trailing newline) written
    // BEFORE the fork must reach fd 1 first.
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if let Ok(ch) = c.spawn() {
        let pid = ch.id();
        __SH_BGPID.store(i32::try_from(pid).unwrap_or(i32::MAX), Ordering::SeqCst);
        __SH_BG.lock().unwrap().push((pid, ch));
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=bg
pub fn __sh_bg(cmd: &str) {
    let mut c = std::process::Command::new("bash");
    c.arg("-c").arg(cmd);
    // The child inherits fd 1 raw and may write while this program still
    // holds buffered stdout, so a `printf 'x'` (no trailing newline) written
    // BEFORE the fork must reach fd 1 first. Bash writes its own output
    // immediately; flushing here is what keeps that order. (Measured: without
    // it, `printf 'A1:'; cat f & wait; printf 'A2\n'` printed the child's
    // line first.)
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if let Ok(ch) = c.spawn() {
        let pid = ch.id();
        __SH_BGPID.store(i32::try_from(pid).unwrap_or(i32::MAX), Ordering::SeqCst);
        __SH_BG.lock().unwrap().push((pid, ch));
    }
}
// @@sh_rt:endkey

// @@sh_rt:key=fexists
pub fn __sh_fexists(s: &str) -> bool { std::path::Path::new(s).exists() }
// @@sh_rt:endkey

// @@sh_rt:key=fdir
pub fn __sh_fdir(s: &str) -> bool { std::path::Path::new(s).is_dir() }
// @@sh_rt:endkey

// @@sh_rt:key=freg
pub fn __sh_freg(s: &str) -> bool { std::path::Path::new(s).is_file() }
// @@sh_rt:endkey

// @@sh_rt:key=fsym
pub fn __sh_fsym(s: &str) -> bool {
    std::fs::symlink_metadata(s).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=fread
pub fn __sh_fread(s: &str) -> bool { std::fs::File::open(s).is_ok() }
// @@sh_rt:endkey

// @@sh_rt:key=fwrite
pub fn __sh_fwrite(s: &str) -> bool {
    std::fs::OpenOptions::new().write(true).open(s).is_ok()
}
// @@sh_rt:endkey

// @@sh_rt:key=fexec
pub fn __sh_fexec(s: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(s).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}
// @@sh_rt:endkey

// @@sh_rt:key=fsize
pub fn __sh_fsize(s: &str) -> i64 {
    // `Metadata::len()` is u64 on every target; a file size fits a usize, so
    // the conversion is exact and `__sh_i64` keeps its one input shape.
    std::fs::metadata(s)
        .map(|m| __sh_i64(usize::try_from(m.len()).unwrap_or(usize::MAX)))
        .unwrap_or(0)
}
// @@sh_rt:endkey

// @@sh_rt:key=aindex
pub fn __sh_aindex(v: &[Word], k: i64) -> String {
    v.get(k as usize).map(|w| w.to_string()).unwrap_or_default()
}
// @@sh_rt:endkey


// ── the renderer's view of this file ────────────────────────────────────────
//
// The two directions are tied together here, not by hope: `group()` IS the
// renderer's source (so a single-sided edit is impossible by construction),
// and the tests below assert the properties the emitted text relies on.

const SRC: &str = include_str!("sh_rt.rs");

/// The group marker, assembled so this file never contains the marker sequence
/// itself: `group_keys` scans `SRC`, and a contiguous literal here would look
/// like a group of its own.
const MARK: &str = concat!("// @@sh_rt:", "key=");

/// Drop the `pub ` this file needs and the emitted text does not.
fn strip_pub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        out.push_str(line.strip_prefix("pub ").unwrap_or(line));
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

/// The renderer's text for one helper group: exactly the bytes a generated
/// program carries.
pub fn group(key: &str) -> String {
    let start = format!("{MARK}{key}\n");
    let at = SRC
        .find(&start)
        .unwrap_or_else(|| panic!("sh_rt: unknown helper group `{key}`"))
        + start.len();
    let end = SRC[at..]
        .find("// @@sh_rt:endkey")
        .unwrap_or_else(|| panic!("sh_rt: unterminated helper group `{key}`"))
        + at;
    let mut text = SRC[at..end].to_string();
    let wrapper = format!("pub mod g_{key} {{\nuse super::*;\n");
    if let Some(rest) = text.strip_prefix(&wrapper) {
        text = rest.strip_suffix("}\n").unwrap_or(rest).to_string();
    }
    strip_pub(&text)
}

/// Every helper group this file defines, in file order. The renderer's
/// `HELPER_ORDER` must be exactly this set — one direction for a group with no
/// renderer arm (dead text nobody can emit, drifted away from the registry),
/// the other for a renderer key with no group (a panic at render time).
pub fn group_keys() -> Vec<&'static str> {
    SRC.match_indices(MARK)
        .map(|(at, _)| {
            let rest = &SRC[at + MARK.len()..];
            rest.split('\n').next().unwrap_or_default()
        })
        .collect()
}

/// The state declarations a generated program emits, by the name the renderer
/// asks for (`Word`, `SH_OUT`, …). One copy, in this file.
pub fn decl(name: &str) -> String {
    let at = SRC
        .find("// @@sh_rt:decl\n")
        .expect("sh_rt: state declarations");
    let end = SRC[at..]
        .find("// @@sh_rt:enddecl")
        .expect("sh_rt: state declarations") + at;
    let needle = format!("pub static __{name}:");
    let type_needle = format!("pub type {name} =");
    for line in SRC[at..end].lines() {
        // a plain item, or a `thread_local!` whose one item is this static
        if line.starts_with(&needle)
            || line.starts_with(&type_needle)
            || (line.starts_with("thread_local! { pub static __") && line.contains(&needle))
        {
            return line.replacen("pub ", "", 1);
        }
    }
    panic!("sh_rt: no declaration for `{name}`");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every helper group the renderer can ask for exists, and the text it
    /// hands back is Rust the crate itself compiles: the group bodies are this
    /// module, so a syntax error in one is a `cargo build` failure.
    #[test]
    fn every_group_is_present_and_non_empty() {
        for key in [
            "lines", "q", "q_printf", "wq", "cat", "pow", "add", "sub", "mul", "neg", "shl",
            "shr", "div", "mod", "arith_at", "printf_b", "echo_esc", "num_i64", "atoi",
            "atou", "atof", "print_words", "print_words_noesc", "local_guard", "puts",
            "printf_conv", "printf", "capture", "cap_bytes", "capture_rc", "vars_fork", "vars",
            "vars_put", "vars_put_ro", "vars_unset", "vars_unset_ro", "vars_ro", "vars_i",
            "vars_s", "vars_w", "vars_n", "vars_m", "pipe", "stage", "ps", "spawn", "run",
            "run_argv", "run_traps", "readline", "ifs", "read_fields", "split_ifs", "globlike",
            "fnmatch", "strippre", "stripsuf", "replace", "substr", "case", "len", "basename",
        ] {
            let text = group(key);
            assert!(!text.trim().is_empty(), "empty group `{key}`");
            assert!(!text.contains("pub "), "`{key}` still carries `pub`");
        }
    }

    #[test]
    fn arithmetic_wraps_like_bash_in_every_build() {
        assert_eq!(__sh_add(i64::MAX, 1), i64::MIN);
        assert_eq!(__sh_sub(i64::MIN, 1), i64::MAX);
        assert_eq!(__sh_mul(i64::MAX, 2), -2);
        assert_eq!(__sh_neg(i64::MIN), i64::MIN);
        // bash: 2^64 wraps to 0 on conversion, and `$(( 1 << 64 ))` is 1.
        assert_eq!(__sh_shl(1, 64), 1);
        assert_eq!(__sh_shl(1, -1), i64::MIN);
        assert_eq!(__sh_shr(-1, 1), -1);
    }

    #[test]
    fn pow_is_bash_pow() {
        assert_eq!(__sh_pow(2, 10), 1024);
        assert_eq!(__sh_pow(2, 0), 1);
        // bash: a negative exponent is 1, not a fraction and not a panic
        assert_eq!(__sh_pow(2, -1), 1);
        assert_eq!(__sh_pow(2, 63), i64::MIN);
        assert_eq!(__sh_pow(0, 0), 1);
    }

    #[test]
    fn atoi_reads_what_bash_reads() {
        assert_eq!(__sh_atoi("42"), 42);
        assert_eq!(__sh_atoi("  -7 "), -7);
        assert_eq!(__sh_atoi("0x1f"), 31);
        assert_eq!(__sh_atoi("0X10"), 16);
        // measured: `bash -c 'echo $(( -0x10 ))'` prints -16 — the sign is
        // part of the number, the base prefix still applies
        assert_eq!(__sh_atoi("-0x10"), -16);
        assert_eq!(__sh_atoi(""), 0);
        assert_eq!(__sh_atoi("12abc"), 0);
        // measured: `bash -c 'echo $(( 010 ))'` prints 8 (octal, base 0)
        assert_eq!(__sh_atoi("010"), 8);
        assert_eq!(__sh_atoi("0xzz"), 0);
    }

    #[test]
    fn int_len_counts_the_decimal_text() {
        for n in [0i64, 1, 7, -7, 42, -42, 1000, -1000, i64::MAX, i64::MIN] {
            let want = i64::try_from(n.to_string().chars().count()).unwrap_or(i64::MAX);
            assert_eq!(__sh_int_len(n), want, "int_len of {n}");
        }
    }

    #[test]
    fn atou_keeps_the_top_bit() {
        assert_eq!(__sh_atou("18446744073709551615"), u64::MAX);
        assert_eq!(__sh_atou("0xff"), 255);
        assert_eq!(__sh_atou(" -1 "), 0, "bash's unsigned read rejects a sign");
        assert_eq!(__sh_atou("junk"), 0);
    }

    #[test]
    fn atof_and_len_and_basename() {
        assert_eq!(__sh_atof(" 2.5 "), 2.5);
        assert_eq!(__sh_atof("nope"), 0.0);
        // characters, not bytes: `e` + U+0301 is two chars
        assert_eq!(__sh_len("e\u{301}"), 2);
        assert_eq!(__sh_len(""), 0);
        assert_eq!(__sh_basename("/a/b/c.txt"), "c.txt");
        assert_eq!(__sh_basename("plain"), "plain");
        assert_eq!(__sh_basename("/a/b/"), "");
        assert_eq!(__sh_i64(0), 0);
        assert_eq!(__sh_i64(usize::MAX), i64::MAX);
    }

    /// The state-touching helpers, driven directly: the store, the sink, the
    /// printf decomposition and the pipeline runner all construct what they
    /// need here. One test, because they share the module's process-wide
    /// state (the same reason a generated program has exactly one of it).
    #[test]
    fn state_touching_helpers_run_without_a_generated_program() {
        // ── the variable store ──────────────────────────────────────────
        __sh_v_set_s("greeting", "hi there");
        assert_eq!(__sh_v_s("greeting"), "hi there");
        __sh_v_set_i("n", 41);
        assert_eq!(__sh_v_i("n") + 1, 42);
        __sh_v_set_w("ws", vec![Word::Borrowed("a"), Word::Borrowed("b c")]);
        assert_eq!(__sh_v_w("ws").len(), 2);
        assert_eq!(__sh_v_w_at("ws", 1).as_ref(), "b c");
        __sh_v_set_n("ns", vec![3, 4]);
        assert_eq!(__sh_v_i("ns"), 3, "a scalar read of an array is element 0");
        __sh_v_unset("greeting");
        assert_eq!(__sh_v_s("greeting"), "", "unset reads empty");
        assert_eq!(__sh_v_i("missing"), 0, "unset reads zero as a number");

        // ── printf, one function, the format the renderer ships ─────────
        let args = [Word::Borrowed("42"), Word::Borrowed("ok"), Word::Borrowed("255")];
        assert_eq!(__sh_printf("%05d|%s|%x\n", &args), "00042|ok|ff\n");
        assert_eq!(__sh_printf("%s-%s", &[Word::Borrowed("a")]), "a-", "missing args read empty");
        assert_eq!(__sh_printf::<Word>("plain\n", &[]), "plain\n");

        // ── the print path writes the sink this module owns ─────────────
        *__SH_OUT.lock().unwrap() = Some(Vec::new());
        __sh_print_words(&[&["a", "b c"]], true, false);
        let out = __SH_OUT.lock().unwrap().take().expect("sink");
        assert_eq!(String::from_utf8(out).unwrap(), "a b c\n");
        // the escaping group is a separate shape with its own escape arm
        *__SH_OUT.lock().unwrap() = Some(Vec::new());
        g_print_words::__sh_print_words(&[&["a\\tb"]], false, true);
        let out = __SH_OUT.lock().unwrap().take().expect("sink");
        assert_eq!(String::from_utf8(out).unwrap(), "a\tb");

        // ── the pipeline runner spawns a real child ─────────────────────
        // (the merged state is what tells it to pipe the child's stdout)
        __SH_STATE.lock().unwrap().out = Some(Vec::new());
        let argv = [Word::Borrowed("/bin/echo"), Word::Borrowed("hi")];
        let child = __sh_ps_spawn(&argv, None).expect("spawn");
        let done = child.wait_with_output().expect("wait");
        __SH_STATE.lock().unwrap().out = None;
        assert_eq!(String::from_utf8_lossy(&done.stdout), "hi\n");
        assert!(done.status.success(), "child exit 0");
    }

    /// `read -r a b` splits the line it already holds, so the fields are
    /// SLICES of it — `Vec<&str>`, no per-field `String`. The table is the
    /// splitter's own semantics (which the corpus pins against bash): leading
    /// and repeated IFS whitespace, a non-whitespace IFS, the remainder field,
    /// a one-target read, and a multi-byte line.
    #[test]
    fn read_fields_are_slices_of_the_line() {
        assert_eq!(__sh_read_fields("  a   b  c  ", " \t\n", 2), vec!["a", "b  c  "]);
        assert_eq!(__sh_read_fields("  a   b  c  ", " \t\n", 4), vec!["a", "b", "c", ""]);
        assert_eq!(__sh_read_fields("a:b:c", ":", 2), vec!["a", "b:c"]);
        assert_eq!(__sh_read_fields("a b", " \t\n", 1), vec!["a b"]);
        assert_eq!(__sh_read_fields("héllo wörld", " \t\n", 2), vec!["héllo", "wörld"]);
        assert_eq!(__sh_read_fields("", " \t\n", 3), vec![""]);
        // and the bytes really are borrowed from the line, not copied
        let line = String::from("x y");
        let f = __sh_read_fields(&line, " \t\n", 2);
        assert_eq!(f[0].as_ptr(), line.as_ptr());
    }

    /// The state is the module's, and the renderer takes its declarations from
    /// here — including the word type every helper signature spells.
    #[test]
    fn state_declarations_are_this_modules() {
        assert_eq!(decl("Word"), "type Word = std::borrow::Cow<'static, str>;");
        assert!(decl("SH_OUT").starts_with("static __SH_OUT:"));
        assert!(decl("SH_RET").contains("__SH_RET"));
        // the word type the signatures use IS `Word`
        let _: Word = Word::Borrowed("x");
    }
}
