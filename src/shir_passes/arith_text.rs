//! arith-text — the `${#name}` expansion and `let`-condition extraction shared
//! by the loop-range fact and the python condition printer.
//!
//! `(( … ))` reaches the IR as `exec`/`builtin` `("let", [Str(text)])`, so a
//! consumer that needs the arithmetic shape must parse that text. Shell
//! arithmetic also allows `${#name}` / `${#arr[@]}` inside it, which is a
//! LENGTH, not a variable: rewriting it to a `__sh_len_<name>` identifier
//! first keeps the parser (and every renderer) unaware of the difference —
//! the python backend already renders that identifier as `len(name)`.

use crate::ir::IrExpr;

/// `${#name}` / `${#arr[@]}` / `${#arr[*]}` → `__sh_len_name`.
pub fn expand_arith_plen(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut rest = s;
    while let Some(pos) = rest.find("${#") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 3..];
        match after.find('}') {
            Some(close) => {
                let inner = &after[..close];
                let name = inner
                    .strip_suffix("[@]")
                    .or_else(|| inner.strip_suffix("[*]"))
                    .unwrap_or(inner);
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    out.push_str("__sh_len_");
                    out.push_str(name);
                } else {
                    out.push_str(&rest[pos..pos + 3 + close + 1]);
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[pos..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// A `test`/`[` comparison of two simple operands, `$a -lt N` / `$a -le $b`.
/// This is only a *shape* verdict (the ascending-range gate); the renderer
/// keeps `loop_range::range_of` as the fact.
pub fn plain_test_cond(cond: &IrExpr) -> bool {
    let IrExpr::Call { func, args } = cond else {
        return false;
    };
    if func != "test" && func != "[" {
        return false;
    }
    // one combined text (`test "$i -lt 10"`) or three operands
    let text = match args.as_slice() {
        [IrExpr::Str(t, _)] => t.clone(),
        [IrExpr::Str(a, _), IrExpr::Str(op, _), IrExpr::Str(b, _)] => format!("{a} {op} {b}"),
        _ => return false,
    };
    let mut parts = text.split_whitespace();
    let (Some(lhs), Some(op), Some(rhs), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let operand = |s: &str| {
        let s = s.strip_prefix('$').unwrap_or(s);
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    matches!(op, "-lt" | "-le") && operand(lhs) && operand(rhs)
}

/// The arithmetic text of a `(( … ))` condition (`exec`/`builtin` `let`).
pub fn let_cond_text(cond: &IrExpr) -> Option<&str> {
    let IrExpr::Call { func, args } = cond else {
        return None;
    };
    if func != "builtin" && func != "exec" {
        return None;
    }
    if !matches!(args.first(), Some(IrExpr::Str(c, _)) if c == "let") {
        return None;
    }
    match args.get(1) {
        Some(IrExpr::Array(items)) => match items.first() {
            Some(IrExpr::Str(text, _)) => Some(text.as_str()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::StrStyle;

    #[test]
    fn length_expansions_become_identifiers() {
        assert_eq!(expand_arith_plen("i < ${#flags}"), "i < __sh_len_flags");
        assert_eq!(expand_arith_plen("i<${#args[@]}"), "i<__sh_len_args");
        assert_eq!(expand_arith_plen("i<${#a[*]}"), "i<__sh_len_a");
        assert_eq!(expand_arith_plen("i < 10"), "i < 10");
        // an unexpandable inner text is left exactly as written
        assert_eq!(expand_arith_plen("${#}"), "${#}");
        assert_eq!(expand_arith_plen("${#a[b]}"), "${#a[b]}");
    }

    fn let_call(text: &str, func: &str) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args: vec![
                IrExpr::Str("let".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![IrExpr::Str(text.to_string(), StrStyle::DoubleQuoted)]),
            ],
        }
    }

    #[test]
    fn a_plain_test_comparison_is_recognised() {
        let one = |t: &str| IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str(t.to_string(), StrStyle::DoubleQuoted)],
        };
        assert!(plain_test_cond(&one("$i -lt 10")));
        assert!(plain_test_cond(&one("i -le $len")));
        // not an ascending comparison, or not two operands
        assert!(!plain_test_cond(&one("$i -gt 10")));
        assert!(!plain_test_cond(&one("-f x")));
        assert!(!plain_test_cond(&one("$i -lt 1 2")));
        assert!(!plain_test_cond(&IrExpr::Int(1)));
    }

    #[test]
    fn let_text_is_extracted_in_both_spellings() {
        assert_eq!(let_cond_text(&let_call("i < 3", "exec")), Some("i < 3"));
        assert_eq!(let_cond_text(&let_call("i < 3", "builtin")), Some("i < 3"));
        assert_eq!(let_cond_text(&IrExpr::Int(1)), None);
        let other = IrExpr::Call {
            func: "exec".to_string(),
            args: vec![IrExpr::Str("echo".to_string(), StrStyle::DoubleQuoted)],
        };
        assert_eq!(let_cond_text(&other), None);
    }
}
