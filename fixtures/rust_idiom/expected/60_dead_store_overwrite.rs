use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn main() {
    let mut hn: i64;
    println!("hoist");
    hn = 3;
    while { let __b = hn > 0; __SH_RC.store(i32::from(!__b), Ordering::SeqCst); __b } {
        hn = __sh_sub(hn, 1);
        println!("hn={hn}");
    }
    println!("hn={hn}");
}