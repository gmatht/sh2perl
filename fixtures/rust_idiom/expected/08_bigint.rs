use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static __SH_ARITH_ERR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_w64(v: num_bigint::BigInt) -> num_bigint::BigInt {
    use num_bigint::BigInt;
    let m = BigInt::from(1u8) << 64usize;
    let mut r = v % &m;
    if r < BigInt::from(0) { r += &m; }
    let half = BigInt::from(1u8) << 63usize;
    if r >= half { r -= &m; }
    r
}

fn main() {
    let big = { let __v = (__sh_w64(num_bigint::BigInt::from(9_223_372_036_854_775_807i64) + num_bigint::BigInt::from(1i64))).to_string(); let __e = __SH_ARITH_ERR.swap(false, Ordering::SeqCst); __SH_RC.store(i32::from(__e), Ordering::SeqCst); if __e { String::new() } else { __v } };
    println!("{big}");
}