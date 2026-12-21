//! The spelling rule for a CHARACTER in emitted python source.
//!
//! `chr(34)` is a python idiom only in the sense that it compiles: a reader
//! writes `'"'`. The emitted text used `chr(N)` because the templates that
//! build bash command strings are easier to author that way (no nested-quote
//! escaping), which is a reason to *build* the text that way, not to leave it
//! in the output.
//!
//! The rule lives here rather than in `python_backend` because it is a
//! property of the emitted TEXT, not of any IR node: the renderer applies it
//! at its text sink ([`respell_chr_lines`]) and again wherever it chooses an
//! f-string delimiter ([`respell_chr`]), so the two cannot disagree. A second
//! python-emitting path calls the same table instead of re-deriving it.
//!
//! Scope is PRINTABLE ascii (32..=126), as decided in
//! `docs/PY-IDIOM-MISSION.md`. Control codes keep `chr(N)`: `chr(10)` spelled
//! `"\n"` would be a backslash inside an f-string replacement field, which
//! changes an f-string decision made earlier in the render (a readability
//! win is not worth a `concatStr` regression), and `chr(0)`/`chr(27)` are not
//! clearer as escapes either.
//!
//! The scan is deliberately conservative: a `chr(` inside a python string
//! LITERAL is left alone, because that text is program DATA (a script may
//! `echo 'chr(34)'`) and rewriting it would change what the program prints.

/// The literal spelling of a printable ascii code, or `None` when `chr(N)`
/// should stay. The returned text is a complete python string expression:
/// one of `'x'`, `'"'`, `"'"`, `'\\'` (backslash).
pub fn py_char_literal(code: u32) -> Option<String> {
    match code {
        // A backslash needs the escape; both quote kinds are spelled with the
        // OTHER delimiter so neither has to be escaped.
        92 => Some(r"'\\'".to_string()),
        39 => Some(r#""'""#.to_string()),
        34 => Some(r#"'"'"#.to_string()),
        32..=126 => {
            // `from_u32` cannot fail in this range; the escapes above cover
            // the only chars that would make the literal wrong.
            char::from_u32(code).map(|c| format!("'{c}'"))
        }
        _ => None,
    }
}

/// Rewrite the printable `chr(<decimal>)` calls in ONE line of emitted python.
/// `None` means the line is unchanged (the common case: no `chr(` at all).
///
/// Quote-aware: the scan tracks a single- or double-quoted string literal
/// (with backslash escapes) and only rewrites outside one. Emitted python is
/// single-line per statement except for embedded `\n`s, so a per-line state is
/// exact; `respell_chr_lines` runs this per line.
pub fn respell_chr(line: &str) -> Option<String> {
    if !line.contains("chr(") {
        return None;
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut changed = false;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                out.push(b as char);
                if b == b'\\' && i + 1 < bytes.len() {
                    // copy the escaped byte verbatim and skip it
                    out.push(bytes[i + 1] as char);
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
                i += 1;
            }
            None => {
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                    out.push(b as char);
                    i += 1;
                    continue;
                }
                // `chr(` at a word boundary only: `__sh_chr(` and `mychr(`
                // are different callables.
                let prev_ok = i == 0
                    || !(bytes[i - 1].is_ascii_alphanumeric()
                        || bytes[i - 1] == b'_'
                        || bytes[i - 1] == b'.');
                if prev_ok && line[i..].starts_with("chr(") {
                    if let Some((code, end)) = parse_decimal_call(bytes, i + 4) {
                        if let Some(lit) = py_char_literal(code) {
                            out.push_str(&lit);
                            i = end;
                            changed = true;
                            continue;
                        }
                    }
                }
                // Not a rewrite: copy this UTF-8 scalar (the templates are
                // ascii, but a program name reaches `emit` through a comment).
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    if changed {
        Some(out)
    } else {
        None
    }
}

/// `123)` starting at `start` (just past `chr(`) -> (123, index after `)`).
/// Anything else (an expression, a hex literal, an empty call) is not a
/// constant printable code and stays `chr(...)`.
fn parse_decimal_call(bytes: &[u8], start: usize) -> Option<(u32, usize)> {
    let mut j = start;
    while j < bytes.len() && bytes[j] == b' ' {
        j += 1;
    }
    let digits_start = j;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j == digits_start || j - digits_start > 3 {
        return None;
    }
    let digits_end = j;
    while j < bytes.len() && bytes[j] == b' ' {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b')' {
        return None;
    }
    let code: u32 = std::str::from_utf8(&bytes[digits_start..digits_end])
        .ok()?
        .parse()
        .ok()?;
    Some((code, j + 1))
}

/// [`respell_chr`] over a multi-line emit, allocating only when a line
/// changes. Every emitted line goes through here, so a template author can
/// keep writing `chr(34)` and the output still reads `'"'`.
pub fn respell_chr_lines(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("chr(") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        match respell_chr(line) {
            Some(s) => {
                out.push_str(&s);
                changed = true;
            }
            None => out.push_str(line),
        }
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_codes_become_literals() {
        assert_eq!(py_char_literal(34).as_deref(), Some("'\"'"));
        assert_eq!(py_char_literal(39).as_deref(), Some("\"'\""));
        assert_eq!(py_char_literal(92).as_deref(), Some("'\\\\'"));
        assert_eq!(py_char_literal(36).as_deref(), Some("'$'"));
        assert_eq!(py_char_literal(59).as_deref(), Some("';'"));
        assert_eq!(py_char_literal(32).as_deref(), Some("' '"));
    }

    #[test]
    fn control_codes_keep_chr() {
        for c in [0u32, 7, 8, 9, 10, 11, 12, 13, 27, 127] {
            assert_eq!(py_char_literal(c), None, "chr({c}) must not respell");
        }
    }

    #[test]
    fn a_printable_call_in_code_is_rewritten() {
        assert_eq!(
            respell_chr("print(x + chr(34) + y)").as_deref(),
            Some("print(x + '\"' + y)")
        );
        // the lone-quote spelling picks the other delimiter
        assert_eq!(
            respell_chr("s.split(chr(39))").as_deref(),
            Some("s.split(\"'\")")
        );
        assert_eq!(
            respell_chr("p.replace(chr(92), '')").as_deref(),
            Some("p.replace('\\\\', '')")
        );
    }

    #[test]
    fn a_string_literal_is_data_and_stays() {
        assert_eq!(respell_chr("print(\"chr(34)\")"), None);
        assert_eq!(respell_chr("print('x chr(39) y')"), None);
        // an escaped quote inside the literal must not end the string early
        assert_eq!(respell_chr("print('a\\' chr(34)')"), None);
    }

    #[test]
    fn lookalike_calls_stay() {
        assert_eq!(respell_chr("__sh_chr(34)"), None);
        assert_eq!(respell_chr("mychr(34)"), None);
        assert_eq!(respell_chr("obj.chr(34)"), None);
        assert_eq!(respell_chr("chr(34 + 1)"), None);
        assert_eq!(respell_chr("chr(c)"), None);
        assert_eq!(respell_chr("chr(0x22)"), None);
    }

    #[test]
    fn a_control_code_call_stays() {
        assert_eq!(respell_chr("text.split(chr(10))"), None);
    }

    #[test]
    fn multi_line_emit_is_rewritten_per_line() {
        let src = "except Exception:\n    print(chr(34))\n";
        assert_eq!(
            respell_chr_lines(src).as_ref(),
            "except Exception:\n    print('\"')\n"
        );
        // no chr at all is a borrow, not a copy
        assert!(matches!(
            respell_chr_lines("x = 1"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn adjacent_calls_all_rewrite() {
        assert_eq!(
            respell_chr("pre = 'IFS=' + chr(36) + chr(39) + chr(92)").as_deref(),
            Some("pre = 'IFS=' + '$' + \"'\" + '\\\\'")
        );
    }
}
