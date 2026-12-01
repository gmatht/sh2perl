use std::sync::atomic::Ordering;

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }


/// Every scalar runtime cell this program uses, in ONE static: the
/// status register (`$?`), the background pid and the arithmetic flags.
/// They are ATOMICS on purpose: a status read must never take a lock,
/// and an arith flag is read from expressions that may already hold the
/// variable store's borrow - so this cell is lock-free and process-wide,
/// and deliberately NOT part of the subshell snapshot.
struct __ShCells {
    rc: std::sync::atomic::AtomicI32,
}
static __SH_CELLS: __ShCells = __ShCells {
    rc: std::sync::atomic::AtomicI32::new(0),
};
fn main() {
    let mut hn: i64;
    println!("hoist");
    hn = 3;
    while { let __b = hn > 0; __SH_CELLS.rc.store(i32::from(!__b), Ordering::SeqCst); __b } {
        hn = __sh_sub(hn, 1);
        println!("hn={hn}");
    }
    println!("hn={hn}");
}