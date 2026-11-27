fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

fn main() {
    let name = "world".to_string();
    let mut count = 0;
    count = __sh_add(count, 1);
    println!("hello {name} {count}");
}