fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

fn main() {
    let mut name = "hello".to_string();
    name = format!("{name} there");
    let mut n = 2;
    n = __sh_mul(n, 3);
    println!("{name} n={n}");
}