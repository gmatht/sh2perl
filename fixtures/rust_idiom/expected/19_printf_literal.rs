use std::sync::atomic::Ordering;
static __SH_ARITH_WORD_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool) {
    // no echo in this program used -e: there is no unescape arm and no
    // `__sh_echo_esc` dependency, and no argument to pass for one.
    // a word's `$((â¦))` arith expansion FAILED (an empty positional
    // makes the expanded text a syntax error) â bash suppresses the
    // WHOLE simple command, not just the word
    if __SH_ARITH_WORD_FAIL.swap(false, Ordering::SeqCst) { return; }
    let mut s = String::new();
    let mut first = true;
    for w in ws {
        // `w: &&[W]`: iterate the slice itself (not `.iter()`, which is the
        // same thing written louder)
        for x in *w {
            if !first { s.push(' '); }
            first = false;
            s.push_str(x.as_ref());
        }
    }
    if nl { s.push('\n'); }
    print!("{s}");
}

type Word = std::borrow::Cow<'static, str>;

fn main() {
    __sh_print_words::<Word>(&[&[format!("name={}\n", "alice").into()]], false);
    __sh_print_words::<Word>(&[&[format!("{}-{}\t{}\n", "a", "b", "c").into()]], false);
    __sh_print_words(&[&["100%\n"]], false);
    __sh_print_words(&[&["braces {a} and {b} stay literal\n"]], false);
}