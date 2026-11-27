use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn main() {
    let mut c: i64 = 3;
    while { let __b = c > 0; __SH_RC.store(i32::from(!__b), Ordering::SeqCst); __b } {
        c = __sh_sub(c, 1);
    }
    println!("{c}");
}