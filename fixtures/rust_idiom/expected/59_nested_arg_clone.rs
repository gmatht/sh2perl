use std::sync::atomic::Ordering;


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
    let b = "seed";
    println!("{}", f("seed"));
    println!("len={}", { use std::convert::TryFrom as _; i64::try_from(b.chars().count()).unwrap_or(i64::MAX) });
    println!("b={b}");
}

fn f(p0: &str) -> String {
    let t = p0;
    __SH_CELLS.rc.store(0, Ordering::SeqCst);
    format!("t={t}")
}