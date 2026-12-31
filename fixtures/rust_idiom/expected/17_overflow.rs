use std::sync::atomic::Ordering;


fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }

fn __sh_div(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_CELLS.arith_err.store(true, Ordering::SeqCst); 0 } else { a.wrapping_div(b) }
}

fn __sh_mod(a: i64, b: i64) -> i64 {
    if b == 0 { __SH_CELLS.arith_err.store(true, Ordering::SeqCst); 0 } else { a.wrapping_rem(b) }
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
    let mut a: i64 = 0;
    let mut i: i64 = 0;
    while { let __b = i < 2; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        a = __sh_add(a, 2_000_000_000);
        i = __sh_add(i, 1);
    }
    let b: i64 = __sh_mul(a, a);
    println!("{b}");
    println!("{}", __sh_mul(a, 3));
    println!("{}", __sh_sub(b, 1));
    println!("{}", __sh_shl(1, 64));
    println!("{}", __sh_shl(1, 65));
    println!("{}", __sh_shl(1, __sh_neg(1)));
    println!("{}", __sh_shr(__sh_neg(1), 64));
    let mut mmax: i64 = 1;
    mmax = __sh_shl(mmax, 63);
    println!("{}", (__sh_div(mmax, __sh_neg(1))));
    println!("{}", (__sh_mod(mmax, __sh_neg(1))));
    println!("{}", __sh_neg(mmax));
    println!("{}", __sh_sub(mmax, 1));
    println!("{}", __sh_add(mmax, mmax));
    let mut big: i64 = 5;
    let mut j: i64 = 0;
    while { let __b = j < 6; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        big = __sh_mul(big, 1000);
        j = __sh_add(j, 1);
    }
    println!("{}", __sh_mul(big, 2));
    println!("{}", __sh_shl(big, 2));
}