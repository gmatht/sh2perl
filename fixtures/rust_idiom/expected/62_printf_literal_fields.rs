use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;




thread_local! { static __SH_VARS: std::cell::RefCell<__ShStore> = std::cell::RefCell::new(__ShStore { outfile: std::rc::Rc::new(std::cell::RefCell::new(None)), vars: std::collections::BTreeMap::new() }); }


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
    __SH_VARS.with(|v| { if let Some(f) = v.borrow().outfile.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).out.as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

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
    outfile: std::rc::Rc<std::cell::RefCell<Option<std::fs::File>>>,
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
    out: Option<Vec<u8>>,
    stdin: Option<Box<dyn std::io::Read + Send>>,
    stdin_path: Option<std::path::PathBuf>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    out: None,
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
    arith_word_fail: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_word_fail: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    __sh_print_words(&[&["   42|42   |00042|+42| 42\n"]]);
    __sh_print_words(&[&["042|     042|   ab|    a\n"]]);
    __sh_print_words(&[&["  abc|    a\n"]]);
    __sh_print_words(&[&["010|00000010|0xff|0X0000FF|42\n"]]);
    {
        let __oldout = __SH_VARS.with(|v| v.borrow().outfile.borrow_mut().take());
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = std::fs::File::create("num.txt").or_else(|_| std::fs::File::open("/dev/null")).ok());
        __sh_print_words(&[&["255\n"]]);
        __SH_VARS.with(|v| *v.borrow().outfile.borrow_mut() = __oldout);
    }
    {
        let __oldin = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin.take();
        let __oldinp = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path.take();
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = std::fs::File::open("num.txt").or_else(|_| std::fs::File::open("/dev/null")).ok().map(|f| Box::new(f) as Box<dyn std::io::Read + Send>);
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = Some(std::path::PathBuf::from("num.txt"));
        let _ = {
let (__ln, __any) = __sh_readline();
let __f = __sh_read_fields(&__ln, " \t\n", 1);
__sh_v_set_s("v", __f.first().copied().unwrap_or_default());
__SH_CELLS.rc.store(i32::from(!__any), Ordering::SeqCst);
__any
};
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin = __oldin;
        __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stdin_path = __oldinp;
    }
    __sh_print_words::<Word>(&[&[format!("{}|   ab\n", __sh_printf_conv('x', "#0", 8, -1, &(__sh_v_s("v"))).unwrap_or_default()).into()]]);
    __sh_print_words(&[&["[abc] 42 -42\n"]]);
    __sh_print_words(&[&["a\nb\n"]]);
    __sh_print_words(&[&["100%|-42\n"]]);
    __sh_print_words(&[&["a\tb|       a\tb|abc\n"]]);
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