use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn main() {
    let mut a: i64 = 0;
    let mut i: i64 = 0;
    while { let __b = i < 2; __SH_RC.store(i32::from(!__b), Ordering::SeqCst); __b } {
        a += 2000000000;
        i += 1;
    }
    let b: i64 = a * a;
    println!("{}", b);
}