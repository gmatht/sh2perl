use std::sync::atomic::Ordering;
static __SH_RC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn main() {
    let b = "seed";
    println!("{}", f("seed".to_string()));
    println!("len={}", { use std::convert::TryFrom as _; i64::try_from(b.chars().count()).unwrap_or(i64::MAX) });
    println!("b={b}");
}

fn f(p0: String) -> String {
    let t = p0;
    __SH_RC.store(0, Ordering::SeqCst);
    format!("t={t}")
}