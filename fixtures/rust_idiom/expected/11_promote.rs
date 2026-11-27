fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn main() {
    let mut count = 0;
    count = __sh_add(count, 1);
    let name = "world".to_string();
    if name.clone().contains("orl") {
        println!("hi {} {}", name.clone(), count);
    }
    let mut total = 0;
    for n in [1, 2, 3] {
        total = __sh_add(total, n);
    }
    println!("total={total}");
}