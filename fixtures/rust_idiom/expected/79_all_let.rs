fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn __sh_env(n: &str) -> String {
    std::env::var(n).unwrap_or_default()
}

fn main() {
    let greeting = "hello";
    let mut count = 0;
    count = __sh_add(count, 1);
    count = __sh_add(count, 2);
    let total = __sh_mul(count, 3);
    println!("{greeting}: count={count} total={total}");
    let spaced = "a  b";
    println!("{spaced}");
    println!("empty=[{}]", __sh_env("nothing_here"));
}