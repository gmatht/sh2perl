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
    let half: i64 = __sh_shl(1, 62);
    let max: i64 = __sh_sub(__sh_add(half, half), 1);
    let min: i64 = __sh_sub(__sh_sub(0, max), 1);
    println!("add={}", __sh_add(max, 1));
    println!("sum={}", __sh_add(max, max));
    println!("sub={}", __sh_sub(min, 1));
    println!("diff={}", __sh_sub(min, min));
    println!("mul={}", __sh_mul(max, 2));
    println!("sq={}", __sh_mul(half, half));
    println!("neg={}", __sh_sub(__sh_neg(max), 2));
    println!("shl={}", __sh_shl(1, 63));
    println!("shl64={}", __sh_shl(1, 64));
    println!("shl76={}", __sh_shl(1, 76));
    println!("shr={}", __sh_shr(__sh_neg(8), 1));
    println!("shrneg={}", __sh_shr(8, __sh_neg(1)));
    println!("div={}", __sh_div(7, __sh_neg(2)));
    println!("div2={}", __sh_div(__sh_neg(7), 2));
    println!("mod={}", __sh_mod(__sh_neg(7), 3));
    println!("mod2={}", __sh_mod(7, __sh_neg(3)));
    println!("divext={}", __sh_div(min, __sh_neg(1)));
    println!("modext={}", __sh_mod(min, __sh_neg(1)));
    println!("shrwide={} shlwide={}", __sh_shr(__sh_neg(1), 70), __sh_shl(__sh_neg(1), 65));
    let mut acc: i64 = max;
    acc = __sh_add(acc, 1);
    println!("assign={acc}");
    let mut prod: i64 = max;
    prod = __sh_mul(prod, 2);
    println!("mulassign={prod}");
    let mut ctr: i64 = max;
    let __sh_arith_v0 = { let __o = ctr; ctr = __sh_add(ctr, 1); __o };
    let __n1 = if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v0 };
    __SH_CELLS.rc.store(i32::from(__n1 == 0), Ordering::SeqCst);
    println!("inc={ctr}");
    let mut down: i64 = min;
    let __sh_arith_v2 = { let __o = down; down = __sh_sub(down, 1); __o };
    let __n3 = if __SH_CELLS.arith_err.swap(false, Ordering::SeqCst) { 0 } else { __sh_arith_v2 };
    __SH_CELLS.rc.store(i32::from(__n3 == 0), Ordering::SeqCst);
    println!("dec={down}");
    let mut total: i64 = 0;
    let mut step: i64 = 0;
    while { let __b = step < 3; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        total = __sh_add(total, max);
        step = __sh_add(step, 1);
    }
    println!("loop={total}");
    let mut macc: i64 = 1;
    let mut n: i64 = 0;
    while { let __b = n < 70; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        macc = __sh_mul(macc, 3);
        n = __sh_add(n, 1);
    }
    println!("mulloop={macc}");
}