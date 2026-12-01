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

fn __sh_printf<W: AsRef<str>>(fmt: &str, args: &[W]) -> String {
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
                            n *= 8 + (ch[i + k] as u32 - '0' as u32); k += 1;
                        }
                        out.push(char::from_u32(n & 0xff).unwrap_or('\0'));
                        i += k - 1;
                    }
                    'x' => {
                        let mut n = 0; let mut k = 0;
                        while k < 2 && i + 1 + k < ch.len() && ch[i + 1 + k].is_ascii_hexdigit() {
                            n *= 16 + ch[i + 1 + k].to_digit(16).unwrap_or(0); k += 1;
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
                // width means `-` (left justify) on the absolute value â the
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
                // C LENGTH MODIFIERS (`%lld`, `%zu`, `%hhd`) â skip them:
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
                    // Both STOP the output here, as a bad directive does â no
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
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
type Word = std::borrow::Cow<'static, str>;

fn main() {
    let fmt = format!("{}|{}|{}|{}|{}|{}|{}|{}|{}\\n", "%#o", "%#08o", "%08.3o", "%#.4x", "%#08x", "%+.3d", "% 08d", "%05s", "%05c");
    __sh_print_words::<Word>(&[&[/* __sh_printf kept: the format is a run-time value (a store read, a variable or a substitution result), not a render-time literal */ __sh_printf(&fmt, &["8", "8", "8", "16", "255", "7", "5", "ab", "xy"]).into()]]);
    let bfmt = format!("{}|{}|{}|{}|{}\\n", "%10b", "%-10b", "%010b", "%.3b", "%10.2b");
    __sh_print_words::<Word>(&[&[/* __sh_printf kept: the format is a run-time value (a store read, a variable or a substitution result), not a render-time literal */ __sh_printf(&bfmt, &["a\\tb", "a\\tb", "ab", "abcdef", "abcdef"]).into()]]);
}