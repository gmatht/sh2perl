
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
    let __new = vec!["alpha".into(), "beta".into(), "gamma".into()]; __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv = __new;
    println!("slice={}", { let __v = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.clone(); let __o = (1usize).min(__v.len()); let __l = if 2 < 0 { __sh_i64(__v.len().saturating_sub(__o)) } else { 2 }; let __e = usize::try_from(__sh_i64(__o) + __l).unwrap_or(0).max(__o).min(__v.len()); __v[__o..__e].join(" ") });
    println!("one={}", { let __v = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.clone(); let __o = (0usize).min(__v.len()); let __l = if 1 < 0 { __sh_i64(__v.len().saturating_sub(__o)) } else { 1 }; let __e = usize::try_from(__sh_i64(__o) + __l).unwrap_or(0).max(__o).min(__v.len()); __v[__o..__e].join(" ") });
    println!("rest={}", { let __v = __SH_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).argv.clone(); let __o = (1usize).min(__v.len()); let __l = if i64::MIN < 0 { __sh_i64(__v.len().saturating_sub(__o)) } else { i64::MIN }; let __e = usize::try_from(__sh_i64(__o) + __l).unwrap_or(0).max(__o).min(__v.len()); __v[__o..__e].join(" ") });
}