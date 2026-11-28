use std::sync::atomic::Ordering;

static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_div(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_div(b) }
}

fn __sh_mod(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_ARITH_ERR.store(true, Ordering::SeqCst); 0 } else { a.wrapping_rem(b) }
}

/// The diagnostic prefix a shell diagnostic carries: bash prints `$0`, and
/// the emitted program's `$0` is its own argv[0].
fn __sh_prog() -> String {
    std::env::args().next().unwrap_or_default()
}

fn main() {
    let mut mmax: i64 = 1;
    mmax = __sh_shl(mmax, 63);
    let mut hi: i64 = __sh_sub(mmax, 1);
    let __sh_arith_v0 = { let __o = hi; hi = __sh_add(hi, 1); __o };
    let __n1 = if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v0 };
    __SH_RC.store(i32::from(__n1 == 0), Ordering::SeqCst);
    println!("{hi}");
    let __sh_arith_v2 = { let __o = hi; hi = __sh_sub(hi, 1); __o };
    let __n3 = if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v2 };
    __SH_RC.store(i32::from(__n3 == 0), Ordering::SeqCst);
    println!("{hi}");
    let __sh_arith_v4 = { hi = __sh_sub(hi, 1); hi };
    let __n5 = if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v4 };
    __SH_RC.store(i32::from(__n5 == 0), Ordering::SeqCst);
    println!("{hi}");
    let __sh_arith_v6 = { hi = __sh_add(hi, hi); hi };
    let __n7 = if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v6 };
    __SH_RC.store(i32::from(__n7 == 0), Ordering::SeqCst);
    println!("{hi}");
    let mut n: i64 = 1;
    n = __sh_shl(n, 63);
    println!("{}", __sh_div(n, __sh_neg(1)));
    println!("{}", __sh_mod(n, __sh_neg(1)));
    println!("{}", __sh_neg(n));
    println!("{}", __sh_shl(1, 70));
    println!("{}", __sh_shr(__sh_neg(1), 70));
}