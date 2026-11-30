use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }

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
    let big = { let __v = (-9_223_372_036_854_775_808i64).to_string(); let __e = __SH_ARITH_ERR.swap(false, Ordering::SeqCst); __SH_RC.store(i32::from(__e), Ordering::SeqCst); if __e { String::new() } else { __v } };
    println!("big={big}");
    println!("sum={}", __sh_add(big.trim().parse::<i64>().unwrap_or(0), big.trim().parse::<i64>().unwrap_or(0)));
    println!("diff={}", __sh_sub(big.trim().parse::<i64>().unwrap_or(0), 1));
    println!("prod={}", __sh_mul(big.trim().parse::<i64>().unwrap_or(0), 3));
    println!("div={}", __sh_div(big.trim().parse::<i64>().unwrap_or(0), 3));
    println!("divovf={}", __sh_div(big.trim().parse::<i64>().unwrap_or(0), __sh_neg(1)));
    println!("mod={}", __sh_mod(big.trim().parse::<i64>().unwrap_or(0), 7));
    println!("shl={}", __sh_shl(big.trim().parse::<i64>().unwrap_or(0), 2));
    println!("shr={}", __sh_shr(big.trim().parse::<i64>().unwrap_or(0), 1));
    println!("huge={}", -2_537_764_290_115_403_777i64);
    println!("hex={}", -1);
    println!("pow={}", __sh_pow(2,70));
    println!("zero={}", 0);
    println!("acc={}", __sh_add(__sh_mul(__sh_shl(1, 62), 4), 7));
    println!("mix={}", __sh_mul(9_223_372_036_854_775_807i64, 9_223_372_036_854_775_807i64));
}