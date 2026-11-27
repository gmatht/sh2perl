use std::sync::atomic::Ordering;
type Word = std::borrow::Cow<'static, str>;

static __SH_OUT: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
thread_local! { static __SH_OUTFILE_TL: std::cell::RefCell<Option<std::fs::File>> = const { std::cell::RefCell::new(None) }; }

static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_q_printf(s: &str) -> String {
    if s.is_empty() { return "''".to_string(); }
    let mut ansi = false;
    for c in s.chars() {
        if (c as u32) < 32 || c as u32 == 127 { ansi = true; }
    }
    if ansi {
        // control chars â bash switches to $'...' ANSI-C quoting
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
        return format!("$'{body}'");
    }
    // plain word â backslash-escape the shell metachars bash %q escapes
    let mut o = String::new();
    for c in s.chars() {
        match c {
            ' ' | '\'' | '\\' | '"' | '$' | '`' => { o.push('\\'); o.push(c); }
            _ => o.push(c),
        }
    }
    o
}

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

fn __sh_atoi(s: &str) -> i64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<i64>().unwrap_or(0)
}

fn __sh_atou(s: &str) -> u64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u64>().unwrap_or(0)
}

fn __sh_atof(s: &str) -> f64 {
    s.trim().parse().unwrap_or(0.0)
}

fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool) {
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
    if nl { s.push('\n'); }
    let mut used = false;
    __SH_OUTFILE_TL.with(|v| { if let Some(f) = v.borrow_mut().as_mut() { let _ = std::io::Write::write_all(f, s.as_bytes()); used = true; } });
    if used { return; }
    if let Some(b) = __SH_OUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
        b.extend_from_slice(s.as_bytes());
        return;
    }
    print!("{s}");
}

fn __sh_printf(fmt: &str, args: &[Word]) -> String {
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
                let mut width = String::new();
                while jp < ch.len() && ch[jp].is_ascii_digit() { width.push(ch[jp]); jp += 1; }
                let mut prec: Option<String> = None;
                if jp < ch.len() && ch[jp] == '.' {
                    jp += 1;
                    let mut p = String::new();
                    while jp < ch.len() && ch[jp].is_ascii_digit() { p.push(ch[jp]); jp += 1; }
                    prec = Some(p);
                }
                // C LENGTH MODIFIERS (`%lld`, `%zu`, `%hhd`) â skip them:
                // an unconsumed 'l' leaked into the output verbatim
                // (corpus-c 008_sized_ints printed "4000000000ld")
                while jp < ch.len() && "lhLzjt".contains(ch[jp]) { jp += 1; }
                if jp >= ch.len() { out.push('%'); break; }
                let conv = ch[jp];
                i = jp + 1;
                if conv == '%' { out.push('%'); continue; }
                let arg = args.get(ai).map(ToString::to_string).unwrap_or_default();
                ai += 1;
                let want: usize = width.parse().unwrap_or(0);
                let left = flags.contains('-');
                let zero = flags.contains('0');
                let p = prec.as_ref().map_or(-1, |s| s.parse().unwrap_or(0));
                let pu = usize::try_from(p).unwrap_or(0);
                let mut piece;
                match conv {
                    's' => {
                        piece = arg.clone();
                        if p >= 0 { piece = piece.chars().take(pu).collect(); }
                    }
                    'b' => {
                        piece = __sh_printf_b(&arg);
                        if p >= 0 { piece = piece.chars().take(pu).collect(); }
                    }
                    'q' => { piece = __sh_q_printf(&arg); }
                    'c' => { piece = arg.chars().next().map(|c| c.to_string()).unwrap_or_default(); }
                    'd' | 'i' => { piece = (__sh_atoi(&arg)).to_string(); }
                    'u' => { piece = (__sh_atou(&arg)).to_string(); }
                    'o' => { piece = format!("{:o}", __sh_atou(&arg)); }
                    'x' => { piece = format!("{:x}", __sh_atou(&arg)); }
                    'X' => { piece = format!("{:X}", __sh_atou(&arg)); }
                    'f' | 'F' | 'g' | 'G' => {
                        let fv = __sh_atof(&arg);
                        let p2 = if p < 0 { 6 } else { pu };
                        piece = format!("{fv:.p2$}");
                    }
                    'e' | 'E' => {
                        let fv = __sh_atof(&arg);
                        let p2 = if p < 0 { 6 } else { pu };
                        piece = format!("{fv:.p2$e}");
                        if conv == 'E' { piece = piece.to_uppercase(); }
                    }
                    _ => { piece = arg.clone(); }
                }
                if want > piece.chars().count() {
                    let pad = want - piece.chars().count();
                    if left { piece = format!("{piece}{}", " ".repeat(pad)); }
                    else if zero { piece = format!("{}{piece}", "0".repeat(pad)); }
                    else { piece = format!("{}{piece}", " ".repeat(pad)); }
                }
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

fn main() {
    let fmt = format!("{}/{}\\n", "%s", "%s");
    __sh_print_words::<Word>(&[&[__sh_printf(&fmt, &["a".into(), "b".into()]).into()]], false);
}