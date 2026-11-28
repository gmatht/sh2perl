fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn main() {
    let a = [10, 20, 30];
    let i = "1";
    println!("{}", { let k = i.trim().parse::<i64>().unwrap_or(0); let n = 3; let i = if k < 0 { n + k } else { k }; if i < 0 || i >= n { std::process::exit(1); } a[{ use std::convert::TryFrom as _; usize::try_from(i).unwrap_or(0) }].to_string() });
    let n: i64 = { let k = __sh_add(i.trim().parse::<i64>().unwrap_or(0), 1); let n = 3; let i = if k < 0 { n + k } else { k }; if i < 0 || i >= n { std::process::exit(1); } a[{ use std::convert::TryFrom as _; usize::try_from(i).unwrap_or(0) }] };
    println!("{n}");
}