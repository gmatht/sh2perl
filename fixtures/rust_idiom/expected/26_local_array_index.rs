fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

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

fn main() {
    let a = [10, 20, 30];
    let i = "1";
    println!("{}", { let k = __sh_atoi(i); let n = 3; let i = if k < 0 { n + k } else { k }; if i < 0 || i >= n { std::process::exit(1); } a[{ use std::convert::TryFrom as _; usize::try_from(i).unwrap_or(0) }].to_string() });
    let n: i64 = { let k = __sh_add(__sh_atoi(i), 1); let n = 3; let i = if k < 0 { n + k } else { k }; if i < 0 || i >= n { std::process::exit(1); } a[{ use std::convert::TryFrom as _; usize::try_from(i).unwrap_or(0) }] };
    println!("{n}");
}