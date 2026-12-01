use std::sync::atomic::Ordering;


fn __sh_w64(v: num_bigint::BigInt) -> num_bigint::BigInt {
    use num_bigint::BigInt;
    let m = BigInt::from(1u8) << 64usize;
    let mut r = v % &m;
    if r < BigInt::from(0) { r += &m; }
    let half = BigInt::from(1u8) << 63usize;
    if r >= half { r -= &m; }
    r
}


/// Every scalar runtime cell this program uses, in ONE static: the
/// status register (`$?`), the background pid and the arithmetic flags.
/// They are ATOMICS on purpose: a status read must never take a lock,
/// and an arith flag is read from expressions that may already hold the
/// variable store's borrow - so this cell is lock-free and process-wide,
/// and deliberately NOT part of the subshell snapshot.
struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
    arith_err: std::sync::atomic::AtomicBool,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
    arith_err: std::sync::atomic::AtomicBool::new(false),
};
fn main() {
    let big = { let __v = (__sh_w64(num_bigint::BigInt::from(9_223_372_036_854_775_807i64) + num_bigint::BigInt::from(1i64))).to_string(); let __e = __SH_CELLS.arith_err.swap(false, Ordering::SeqCst); __SH_CELLS.rc.store(i32::from(__e), Ordering::SeqCst); if __e { String::new() } else { __v } };
    println!("{big}");
}