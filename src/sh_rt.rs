//! The emitted Rust runtime helpers, as REAL code in this crate.
//!
//! Every generated program carries its own copy of the `__sh_*` helpers it
//! needs — pruned per program, so a script that never prints never carries
//! `__sh_printf`. That copy is what makes a generated program a single
//! self-contained file, and it is not going away. What was missing is the
//! other side: those helpers existed ONLY as string literals inside the
//! renderer (`rust_backend::helper_source`), so the compiler never saw them
//! and the only way to test one was to render a shell program, write a Rust
//! file, and run it.
//!
//! This module is that other side. The helpers below are written as ordinary
//! `pub fn` items, which means:
//!
//!   * the crate type-checks them on every `cargo build` — a helper that stops
//!     compiling is caught in-repo, not in a generated program;
//!   * `cargo test` exercises their BASH SEMANTICS directly (see the tests at
//!     the bottom): sign handling, `0x` radix, wrapping arithmetic, the
//!     `<<`/`>>` bit mask, `$?`-free junk tolerance;
//!   * the two copies cannot drift: `emitted_text` hands the renderer's own
//!     bytes back out of this file, and
//!     `sh_rt_module_matches_emitted_helpers` asserts that the text the
//!     renderer emits is EXACTLY the text compiled here (minus the `pub`).
//!
//! The cohort is the helpers with no program state: pure functions of their
//! arguments. The state-touching ones (`__sh_print_words`, the variable
//! store, `__sh_printf`, the pipeline runners) read the per-program globals
//! (`__SH_STATE`, `__SH_VARS`, `__SH_CELLS`), which are emitted per program and
//! pruned per program; they follow the same seam once their state is a module
//! value instead of four program-level statics.

/// bash's `$(( ))` integer width: i64, wrapping on overflow in EVERY build.
/// A plain Rust operator panics in a debug build where bash wraps, which is
/// why these exist at all.
pub fn __sh_add(a: i64, b: i64) -> i64 { a.wrapping_add(b) }

pub fn __sh_sub(a: i64, b: i64) -> i64 { a.wrapping_sub(b) }

pub fn __sh_mul(a: i64, b: i64) -> i64 { a.wrapping_mul(b) }

pub fn __sh_neg(a: i64) -> i64 { a.wrapping_neg() }

/// bash (x86 `shl`/`sar`) masks the count to the low 6 bits and wraps on
/// overflow: `$(( 1 << 64 ))` is 1, `$(( 1 << -1 ))` is i64::MIN.
/// `wrapping_shl`/`wrapping_shr` mask the same way; `b & 63` first is that
/// mask spelled so the `u32` conversion is total (no `as` cast to get wrong).
pub fn __sh_shl(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0)) }

pub fn __sh_shr(a: i64, b: i64) -> i64 { use std::convert::TryFrom as _; a.wrapping_shr(u32::try_from(b & 63).unwrap_or(0)) }

pub fn __sh_pow(a: i64, b: i64) -> i64 {
    if b <= 0 { return 1; }
    if let Ok(e) = u32::try_from(b) { return a.wrapping_pow(e); }
    let mut r: i64 = 1;
    let mut base = a;
    let mut e = b;
    while e > 0 {
        if e & 1 == 1 { r = r.wrapping_mul(base); }
        e >>= 1;
        if e > 0 { base = base.wrapping_mul(base); }
    }
    r
}

/// A `usize` length as bash's i64, saturating: bash has no 65-bit length, and
/// `as` casts are what clippy refuses in emitted code.
pub fn __sh_i64(n: usize) -> i64 {
    use std::convert::TryFrom as _;
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// bash's `$(( x ))` integer read of a WORD: optional surrounding blanks, an
/// optional `0x`/`0X` radix-16 prefix, otherwise decimal. Anything bash would
/// reject as a number is 0 here — the caller has already decided the word is
/// a number (the interpreter and the fold both refuse the rest).
pub fn __sh_atoi(s: &str) -> i64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<i64>().unwrap_or(0)
}

/// The unsigned read: `printf '%u'` and `%o`/`%x`/`%X` use it, so a value
/// above i64::MAX keeps its bits instead of saturating.
pub fn __sh_atou(s: &str) -> u64 {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).unwrap_or(0);
    }
    t.parse::<u64>().unwrap_or(0)
}

pub fn __sh_atof(s: &str) -> f64 {
    s.trim().parse().unwrap_or(0.0)
}

/// `${#s}`: CHARACTERS, not bytes (bash counts characters in a UTF-8 locale).
pub fn __sh_len(s: &str) -> i64 {
    i64::try_from(s.chars().count()).unwrap_or(i64::MAX)
}

/// `${s##*/}` / `basename`: everything after the last `/`, or the whole word.
pub fn __sh_basename(s: &str) -> String {
    match s.rfind('/') { Some(i) => s[i + 1..].to_string(), None => s.to_string() }
}

/// The text this module COMPILES for `name`, in exactly the shape the renderer
/// emits it: the same bytes with the `pub ` removed. `None` for a helper that
/// has not moved here yet.
///
/// This is what makes one source of truth out of the two copies: the renderer
/// still holds the strings (a generated program must stay self-contained), and
/// `sh_rt_module_matches_emitted_helpers` in `rust_backend` asserts the two are
/// byte-identical, so an edit to one without the other fails a test instead of
/// changing a generated program silently.
#[cfg(test)]
pub fn emitted_text(name: &str) -> Option<String> {
    const SRC: &str = include_str!("sh_rt.rs");
    let needle = format!("pub fn __sh_{name}(");
    let at = SRC.find(&needle)?;
    let open = at + SRC[at..].find('{')?;
    let mut depth = 0usize;
    let mut close = None;
    for (i, c) in SRC[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &SRC[at..=close?];
    Some(body.replacen("pub fn __sh_", "fn __sh_", 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_wraps_like_bash_in_every_build() {
        assert_eq!(__sh_add(i64::MAX, 1), i64::MIN);
        assert_eq!(__sh_sub(i64::MIN, 1), i64::MAX);
        assert_eq!(__sh_mul(i64::MAX, 2), -2);
        assert_eq!(__sh_neg(i64::MIN), i64::MIN);
        // bash: 2^64 wraps to 0 on conversion, and `$(( 1 << 64 ))` is 1.
        assert_eq!(__sh_shl(1, 64), 1);
        assert_eq!(__sh_shl(1, -1), i64::MIN);
        assert_eq!(__sh_shr(-1, 1), -1);
    }

    #[test]
    fn pow_is_bash_pow() {
        assert_eq!(__sh_pow(2, 10), 1024);
        assert_eq!(__sh_pow(2, 0), 1);
        // bash: a negative exponent is 1, not a fraction and not a panic
        assert_eq!(__sh_pow(2, -1), 1);
        assert_eq!(__sh_pow(2, 63), i64::MIN);
        assert_eq!(__sh_pow(0, 0), 1);
    }

    #[test]
    fn atoi_reads_what_bash_reads() {
        assert_eq!(__sh_atoi("42"), 42);
        assert_eq!(__sh_atoi("  -7 "), -7);
        assert_eq!(__sh_atoi("0x1f"), 31);
        assert_eq!(__sh_atoi("0X10"), 16);
        assert_eq!(__sh_atoi("-0x10"), 0, "a signed hex prefix is not bash's shape");
        assert_eq!(__sh_atoi(""), 0);
        assert_eq!(__sh_atoi("12abc"), 0);
        assert_eq!(__sh_atoi("010"), 10, "leading zero is decimal, not octal");
        assert_eq!(__sh_atoi("0xzz"), 0);
    }

    #[test]
    fn atou_keeps_the_top_bit() {
        assert_eq!(__sh_atou("18446744073709551615"), u64::MAX);
        assert_eq!(__sh_atou("0xff"), 255);
        assert_eq!(__sh_atou(" -1 "), 0, "bash's unsigned read rejects a sign");
        assert_eq!(__sh_atou("junk"), 0);
    }

    #[test]
    fn atof_and_len_and_basename() {
        assert_eq!(__sh_atof(" 2.5 "), 2.5);
        assert_eq!(__sh_atof("nope"), 0.0);
        // characters, not bytes: `e` + U+0301 is two chars
        assert_eq!(__sh_len("e\u{301}"), 2);
        assert_eq!(__sh_len(""), 0);
        assert_eq!(__sh_basename("/a/b/c.txt"), "c.txt");
        assert_eq!(__sh_basename("plain"), "plain");
        assert_eq!(__sh_basename("/a/b/"), "");
        assert_eq!(__sh_i64(0), 0);
        assert_eq!(__sh_i64(usize::MAX), i64::MAX);
    }
}
