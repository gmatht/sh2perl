use std::sync::atomic::Ordering;
static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_pow(a: i64, b: i64) -> i64 {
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

fn __sh_div(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_div(b) }
}

fn __sh_mod(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_rem(b) }
}

fn main() {
    let x = __sh_div(7, 2);
    let y = __sh_mod(7, 3);
    let p = __sh_pow(2,10);
    println!("{x} {y} {p}");
}