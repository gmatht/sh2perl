use std::sync::atomic::Ordering;

thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }


fn __sh_echo_esc(text: &str) -> String {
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
                        num *= 8 + (chars[idx + nk] as u32 - '0' as u32); nk += 1;
                    }
                    out.push(char::from_u32(num & 0xff).unwrap_or('\0'));
                    idx += nk - 1;
                }
                'x' => {
                    let mut num = 0; let mut nk = 0;
                    while nk < 2 && idx + 1 + nk < chars.len() && chars[idx + 1 + nk].is_ascii_hexdigit() {
                        num *= 16 + chars[idx + 1 + nk].to_digit(16).unwrap_or(0); nk += 1;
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

fn __sh_printf_b(s: &str) -> String { __sh_echo_esc(s) }

fn __sh_printf_conv(conv: char, flags: &str, want: usize, p: i64, arg: &str) -> Option<String> {
    let pu = usize::try_from(p).unwrap_or(0);
    let left = flags.contains('-');
    let zero = flags.contains('0');
    // PREFIX is the sign or the `x`/`X` base marker: bash puts it BEFORE the
    // zero fill, so `%#08x` of 255 is `0x0000ff` and `%+05d` of 42 is
    // `+0042`, never `0000ff0x`. The `0` of `%#o` is NOT a prefix â C counts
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
        'u' => (__sh_atou(arg)).to_string(),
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
        // of 98 probed `%f` cases, 4 of 70 `%e` and 3 of 70 `%g` â `%.2f` of
        // 1e300 differs in the digit string itself (glibc prints
        // â¦086â¦6144, Rust â¦0525â¦0160), and `%#.0f` of 1.5 is `2.` in bash but
        // `2` in Rust. Reproducing glibc's shortest-form and tie rules would
        // be a second dtoa implementation, so the honest answer is to warn and
        // stop, exactly like bash's bad-directive path.
        'f' | 'F' | 'g' | 'G' | 'e' | 'E' => {
            eprintln!("sh2: printf: `%{conv}': floating-point conversions are not supported by this backend");
            return None;
        }
        // `%q` is REFUSED for the same reason, one step short of matching:
        // `__sh_q_printf` escapes for OUR replay (space, quote, backslash,
        // dollar, backtick) while bash's `%q` has its own rule set â it also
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

fn __sh_atou(s: &str) -> u64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u64>().unwrap_or(0)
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
    stdin: Option<Box<dyn std::io::Read + Send>>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
    stdin: None,
});

/// Every scalar runtime cell this program uses, in ONE static: the
/// status register (`$?`), the background pid and the arithmetic flags.
/// They are ATOMICS on purpose: a status read must never take a lock,
/// and an arith flag is read from expressions that may already hold the
/// variable store's borrow - so this cell is lock-free and process-wide,
/// and deliberately NOT part of the subshell snapshot.
struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
type Word = std::borrow::Cow<'static, str>;

fn main() {
    let name = {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __sh_print_words(&[&["alice"]]);
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
};
    let n = {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __sh_print_words(&[&["-42"]]);
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
};
    let c1 = {
    let __cap_oldout = __SH_OUTFILE_TL.with(|v| v.borrow_mut().take());
    let __old = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = Some(Vec::new());
    let __cap_oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
    __sh_print_words(&[&["x"]]);
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __cap_oldin;
    let __cap = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.take().unwrap_or_default();
    __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out = __old;
    __SH_OUTFILE_TL.with(|v| *v.borrow_mut() = __cap_oldout);
    let mut __s = String::from_utf8_lossy(&__cap).into_owned();
    while __s.ends_with('\n') { __s.pop(); }
    __s
};
    __sh_print_words::<Word>(&[&[format!("name={}|{}|{}\n", __sh_printf_conv('s', "", 5, -1, &(name)).unwrap_or_default(), __sh_printf_conv('s', "-", 5, -1, &(name)).unwrap_or_default(), __sh_printf_conv('s', "", 0, 2, &(name)).unwrap_or_default()).into()]]);
    __sh_print_words::<Word>(&[&[format!("{}|{}|+007|{}\n", __sh_printf_conv('d', "0", 5, -1, &(n)).unwrap_or_default(), __sh_printf_conv('d', "", 3, -1, &(n)).unwrap_or_default(), __sh_printf_conv('d', " 0", 8, -1, &(n)).unwrap_or_default()).into()]]);
    __sh_print_words::<Word>(&[&[format!("[{}][y  ]\n", __sh_printf_conv('c', "", 3, -1, &(c1)).unwrap_or_default()).into()]]);
    __sh_print_words(&[&["a\tb|abc|        ab\n"]]);
    __sh_print_words(&[&["k=7\n"]]);
    __sh_print_words(&[&["     \n"]]);
    __sh_print_words(&[&["[-42][07][ -7][   ab]\n"]]);
}