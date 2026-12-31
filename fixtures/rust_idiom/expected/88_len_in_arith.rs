
fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

fn __sh_i64(n: usize) -> i64 {
    use std::convert::TryFrom as _;
    i64::try_from(n).unwrap_or(i64::MAX)
}


/// Every piece of shell runtime state, behind ONE lock. The fields are
/// exactly the ones this program uses: an unused field would be dead code.
struct __ShState {
    argv: Vec<String>,
}
static __SH_STATE: std::sync::Mutex<__ShState> = std::sync::Mutex::new(__ShState {
    argv: Vec::new(),
});
fn main() {
    let s = "hello";
    println!("len={}", __sh_add({ use std::convert::TryFrom as _; i64::try_from(s.chars().count()).unwrap_or(i64::MAX) }, 1));
    let __new = vec!["a".into(), "b".into(), "c".into()]; __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv = __new;
    println!("params={}", __sh_sub(__sh_i64(__SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.len()), 1));
}