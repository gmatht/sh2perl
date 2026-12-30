// PROOF OF THE REAL `normalize_read`, `cond_let`, AND `wrap_unquoted_vars`
// inside sh2perl/src/transforms/text_ops.rs::normalize_frontend_constructs
//
// `normalize_frontend_constructs` walks a statement list and applies three
// small normalisations. This proof isolates each decision as its own spec.
//
// `normalize_read` rewrites a statement-level `exec`/`builtin` call
// `read VAR` (exactly the arguments `[Str("read"), Array([Str(var)])]`) into
// a `ReadLine` assignment ONLY when the single word is a `Str` that does not
// start with `-`. Every other function name, command name, argument shape,
// word count, word kind, or dash-prefixed variable refuses.
//
// `cond_let` rewrites a condition expression `exec`/`builtin` call
// `let TEXT` (arguments `[Str("let"), Array([Str(text)])]`) ONLY when the
// external `let_cond_from_text(text)` parser accepts the text. That parser is
// modelled as an input verdict `let_ok`, so the shape gate and its order are
// what is proved here.
//
// `wrap_unquoted_vars` scans the argument array at position 1 of an
// `exec`/`builtin` statement call and replaces every BARE `getVar` element
// with `split(getVar)`. It reports `changed = true` iff at least one bare
// `getVar` was present. All other elements (including an already-wrapped
// `split(...)` call) are left alone.
//
// The model represents an expression as `Expr`, one command argument as
// `Arg`, and one statement as `Stmt`. A `walk` decision is not modelled here:
// only the three helpers above.
//
// NOT MODELLED: IR extraction beyond these shapes, `let_cond_from_text`'s
// `parse_arith` (separate proof file `try_normalize_let_cond_spec.rs`), the
// `offered` manifest gate, debug output under SHIR_ECHO_DEBUG, and runtime
// execution.

use vstd::prelude::*;

verus! {

/// The command-argument shapes these helpers distinguish.
pub enum Arg {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// `IrExpr::Array(items)`.
    Array(Seq<Expr>),
    /// Any other argument expression.
    Other,
}

/// The expression shapes these helpers distinguish.
pub enum Expr {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// A bare `IrExpr::Call { func: "getVar", .. }` element.
    GetVar,
    /// An already-wrapped `split(getVar)` element.
    SplitGetVar,
    /// Any other `IrExpr::Call { func, args }`.
    Call(Seq<char>, Seq<Arg>),
    /// Any other expression.
    Other,
}

/// The statement shapes these helpers distinguish.
pub enum Stmt {
    /// `IrStmt::Expr(IrExpr::Call { func, args })`.
    Expr(Expr),
    /// Any other statement (including a non-call expression statement).
    Other,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `func == "exec" || func == "builtin"`.
pub open spec fn is_shell_func(func: Seq<char>) -> bool {
    func == seq!['e', 'x', 'e', 'c'] || func == seq!['b', 'u', 'i', 'l', 't', 'i', 'n']
}

/// `n == "read"`.
pub open spec fn is_read_name(n: Seq<char>) -> bool {
    n == seq!['r', 'e', 'a', 'd']
}

/// `n == "let"`.
pub open spec fn is_let_name(n: Seq<char>) -> bool {
    n == seq!['l', 'e', 't']
}

/// `v.starts_with('-')`.
pub open spec fn starts_with_dash(v: Seq<char>) -> bool {
    v.len() >= 1 && v[0] == '-'
}

// ── the normalize_read decision ──────────────────────────────────────

/// `normalize_read`: accept exactly an `exec`/`builtin` call
/// `[Str("read"), Array([Str(var)])]` whose word does not start with `-`.
pub open spec fn normalize_read_spec(s: Stmt) -> Option<Seq<char>> {
    match s {
        Stmt::Expr(Expr::Call(func, args)) => {
            if is_shell_func(func) && args.len() == 2 {
                match args[0] {
                    Arg::Str(n) => {
                        if is_read_name(n) {
                            match args[1] {
                                Arg::Array(wa) => {
                                    if wa.len() == 1 {
                                        match wa[0] {
                                            Expr::Str(v) => {
                                                if starts_with_dash(v) {
                                                    None
                                                } else {
                                                    Some(v)
                                                }
                                            }
                                            _ => None,
                                        }
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

// ── the cond_let decision ────────────────────────────────────────────

/// `cond_let`: rewrite exactly an `exec`/`builtin` call
/// `[Str("let"), Array([Str(text)])]` when the text parser accepts.
pub open spec fn cond_let_spec(cond: Expr, let_ok: bool) -> bool {
    match cond {
        Expr::Call(func, args) => {
            if is_shell_func(func) && args.len() == 2 {
                match args[0] {
                    Arg::Str(n) => {
                        if is_let_name(n) {
                            match args[1] {
                                Arg::Array(wa) => {
                                    if wa.len() == 1 {
                                        match wa[0] {
                                            Expr::Str(_) => let_ok,
                                            _ => false,
                                        }
                                    } else {
                                        false
                                    }
                                }
                                _ => false,
                            }
                        } else {
                            false
                        }
                    }
                    _ => false,
                }
            } else {
                false
            }
        }
        _ => false,
    }
}

// ── the wrap_unquoted_vars decision ──────────────────────────────────

/// One element replacement: a bare `getVar` becomes `split(getVar)`.
pub open spec fn wrap_item(it: Expr) -> Expr {
    match it {
        Expr::GetVar => Expr::SplitGetVar,
        _ => it,
    }
}

/// Replace every bare `getVar` in an item list.
pub open spec fn wrap_items(items: Seq<Expr>) -> Seq<Expr> {
    Seq::new(items.len(), |i: int| wrap_item(items[i]))
}

/// Is there any bare `getVar` in the item list?
pub open spec fn has_get_var(items: Seq<Expr>) -> bool {
    exists|i: int| 0 <= i < items.len() && items[i] == Expr::GetVar
}

/// The changed flag for an argument list: position 1 must exist, be an
/// `Array`, and contain at least one bare `getVar`.
pub open spec fn wrap_args_changed_cond(args: Seq<Arg>) -> bool {
    args.len() >= 2 && match args[1] {
        Arg::Array(items) => has_get_var(items),
        _ => false,
    }
}

/// `wrap_unquoted_vars` on the argument list: update position 1 if it is an
/// `Array`, and report whether any bare `getVar` was wrapped.
pub open spec fn wrap_args(args: Seq<Arg>) -> (Seq<Arg>, bool) {
    if args.len() >= 2 {
        match args[1] {
            Arg::Array(items) => (
                args.update(1, Arg::Array(wrap_items(items))),
                has_get_var(items),
            ),
            _ => (args, false),
        }
    } else {
        (args, false)
    }
}

/// `wrap_unquoted_vars`: only `exec`/`builtin` statement calls are touched.
pub open spec fn wrap_unquoted_vars_spec(s: Stmt) -> (Stmt, bool) {
    match s {
        Stmt::Expr(Expr::Call(func, args)) => {
            if is_shell_func(func) {
                (Stmt::Expr(Expr::Call(func, wrap_args(args).0)), wrap_args(args).1)
            } else {
                (s, false)
            }
        }
        _ => (s, false),
    }
}

// ── general law: normalize_read ──────────────────────────────────────

/// Acceptance is exactly: shell call, the name `read`, a two-element
/// argument list `[Str(n), Array(wa)]`, one word, and that word is a
/// non-dash `Str`.
pub open spec fn read_shape_ok(stmt: Stmt) -> bool {
    match stmt {
        Stmt::Expr(Expr::Call(func, args)) => {
            is_shell_func(func)
                && args.len() == 2
                && (match args[0] {
                    Arg::Str(n) => is_read_name(n),
                    _ => false,
                })
                && (match args[1] {
                    Arg::Array(wa) => {
                        wa.len() == 1 && match wa[0] {
                            Expr::Str(v) => !starts_with_dash(v),
                            _ => false,
                        }
                    }
                    _ => false,
                })
        }
        _ => false,
    }
}

pub proof fn read_accepted_iff(stmt: Stmt)
    ensures
        normalize_read_spec(stmt).is_some() <==> read_shape_ok(stmt),
{
    match stmt {
        Stmt::Expr(Expr::Call(func, args)) => {
            if is_shell_func(func) && args.len() == 2 {
                match args[0] {
                    Arg::Str(n) => {
                        if is_read_name(n) {
                            match args[1] {
                                Arg::Array(wa) => {
                                    if wa.len() == 1 {
                                        match wa[0] {
                                            Expr::Str(_) => {},
                                            _ => {},
                                        }
                                    }
                                }
                                _ => {},
                            }
                        }
                    }
                    _ => {},
                }
            }
        }
        _ => {},
    }
}

// ── general laws: cond_let ───────────────────────────────────────────

/// `cond_let` is true exactly for the `let` shell-call shape AND the text
/// parser verdict.
pub open spec fn cond_let_shape_ok(cond: Expr) -> bool {
    match cond {
        Expr::Call(func, args) => {
            is_shell_func(func)
                && args.len() == 2
                && (match args[0] {
                    Arg::Str(n) => is_let_name(n),
                    _ => false,
                })
                && (match args[1] {
                    Arg::Array(wa) => {
                        wa.len() == 1 && match wa[0] {
                            Expr::Str(_) => true,
                            _ => false,
                        }
                    }
                    _ => false,
                })
        }
        _ => false,
    }
}

pub proof fn cond_let_accepted_iff(cond: Expr, let_ok: bool)
    ensures
        cond_let_spec(cond, let_ok) <==> cond_let_shape_ok(cond) && let_ok,
{
    match cond {
        Expr::Call(func, args) => {
            if is_shell_func(func) && args.len() == 2 {
                match args[0] {
                    Arg::Str(n) => {
                        if is_let_name(n) {
                            match args[1] {
                                Arg::Array(wa) => {
                                    if wa.len() == 1 {
                                        match wa[0] {
                                            Expr::Str(_) => {},
                                            _ => {},
                                        }
                                    }
                                }
                                _ => {},
                            }
                        }
                    }
                    _ => {},
                }
            }
        }
        _ => {},
    }
}

/// A parser refusal blocks the rewrite even for the right shape.
pub proof fn cond_let_parser_refusal_blocks(text: Seq<char>)
    ensures
        cond_let_spec(
            Expr::Call(
                seq!['e', 'x', 'e', 'c'],
                seq![Arg::Str(seq!['l', 'e', 't']), Arg::Array(seq![Expr::Str(text)])],
            ),
            false,
        ) == false,
        cond_let_spec(
            Expr::Call(
                seq!['e', 'x', 'e', 'c'],
                seq![Arg::Str(seq!['l', 'e', 't']), Arg::Array(seq![Expr::Str(text)])],
            ),
            true,
        ) == true,
{
}

// ── general laws: wrap_unquoted_vars ─────────────────────────────────

/// Replacing one item never produces a bare `getVar`.
pub proof fn wrap_item_not_get_var(it: Expr)
    ensures
        wrap_item(it) != Expr::GetVar,
{
    match it {
        Expr::GetVar => {},
        _ => {},
    }
}

/// Replacing one item is idempotent.
pub proof fn wrap_item_idempotent(it: Expr)
    ensures
        wrap_item(wrap_item(it)) == wrap_item(it),
{
    match it {
        Expr::GetVar => {},
        _ => {},
    }
}

/// `wrap_items` preserves the list length.
pub proof fn wrap_items_len(items: Seq<Expr>)
    ensures
        wrap_items(items).len() == items.len(),
{
}

/// `wrap_items` applies `wrap_item` elementwise.
pub proof fn wrap_items_index(items: Seq<Expr>, i: int)
    requires
        0 <= i < items.len(),
    ensures
        wrap_items(items)[i] == wrap_item(items[i]),
{
}

/// After wrapping, no bare `getVar` remains.
pub proof fn wrap_items_no_get_var(items: Seq<Expr>)
    ensures
        !has_get_var(wrap_items(items)),
{
    assert forall|i: int| 0 <= i < wrap_items(items).len() implies wrap_items(items)[i] != Expr::GetVar by {
        wrap_item_not_get_var(items[i]);
    };
}

/// Wrapping twice equals wrapping once.
pub proof fn wrap_items_idempotent(items: Seq<Expr>)
    ensures
        wrap_items(wrap_items(items)) == wrap_items(items),
{
    let once = wrap_items(items);
    assert forall|i: int| 0 <= i < once.len() implies wrap_items(once)[i] == once[i] by {
        assert(once[i] == wrap_item(items[i]));
        wrap_item_idempotent(items[i]);
    };
    assert(wrap_items(once) =~= once);
}

/// `wrap_args` preserves the argument list length.
pub proof fn wrap_args_len(args: Seq<Arg>)
    ensures
        wrap_args(args).0.len() == args.len(),
{
    if args.len() >= 2 {
        match args[1] {
            Arg::Array(_) => {},
            _ => {},
        }
    }
}

/// The changed flag is exactly the array-at-1-with-bare-getVar condition.
pub proof fn wrap_args_changed_iff(args: Seq<Arg>)
    ensures
        wrap_args(args).1 <==> wrap_args_changed_cond(args),
{
    if args.len() >= 2 {
        match args[1] {
            Arg::Array(_) => {},
            _ => {},
        }
    }
}

/// Position 0 is never touched by `wrap_args`.
pub proof fn wrap_args_head_unchanged(args: Seq<Arg>)
    requires
        args.len() >= 2,
    ensures
        wrap_args(args).0[0] == args[0],
{
    match args[1] {
        Arg::Array(_) => {},
        _ => {},
    }
}

/// A shell call whose second argument is an array gets that array wrapped.
pub proof fn wrap_call_with_array(func: Seq<char>, name: Seq<char>, items: Seq<Expr>)
    requires
        is_shell_func(func),
    ensures
        wrap_unquoted_vars_spec(Stmt::Expr(Expr::Call(
            func, seq![Arg::Str(name), Arg::Array(items)],
        ))).0 == Stmt::Expr(Expr::Call(
            func, seq![Arg::Str(name), Arg::Array(wrap_items(items))],
        )),
        wrap_unquoted_vars_spec(Stmt::Expr(Expr::Call(
            func, seq![Arg::Str(name), Arg::Array(items)],
        ))).1 == has_get_var(items),
{
    let args = seq![Arg::Str(name), Arg::Array(items)];
    assert(args.len() >= 2);
    assert(args[1] == Arg::Array(items));
    assert(wrap_args(args).0.len() == 2);
    assert(wrap_args(args).0[0] == Arg::Str(name));
    assert(wrap_args(args).0[1] == Arg::Array(wrap_items(items)));
    assert(wrap_args(args).0 =~= seq![Arg::Str(name), Arg::Array(wrap_items(items))]);
}

/// A second call to `wrap_unquoted_vars` reports no change.
pub proof fn wrap_args_twice_no_change(args: Seq<Arg>)
    ensures
        wrap_args(wrap_args(args).0).1 == false,
{
    if args.len() >= 2 {
        match args[1] {
            Arg::Array(items) => {
                wrap_items_no_get_var(items);
            }
            _ => {},
        }
    }
}

pub proof fn wrap_unquoted_vars_non_shell_unchanged(func: Seq<char>, args: Seq<Arg>)
    requires
        !is_shell_func(func),
    ensures
        wrap_unquoted_vars_spec(Stmt::Expr(Expr::Call(func, args))).1 == false,
        wrap_unquoted_vars_spec(Stmt::Expr(Expr::Call(func, args))).0
            == Stmt::Expr(Expr::Call(func, args)),
{
}

pub proof fn wrap_unquoted_vars_non_call_unchanged(s: Stmt)
    requires
        match s {
            Stmt::Expr(Expr::Call(_, _)) => false,
            _ => true,
        },
    ensures
        wrap_unquoted_vars_spec(s).1 == false,
        wrap_unquoted_vars_spec(s).0 == s,
{
}

/// `wrap_unquoted_vars` changed exactly when a bare `getVar` was in the
/// shell call's argument array at position 1.
pub proof fn wrap_unquoted_vars_changed_iff(s: Stmt)
    ensures
        wrap_unquoted_vars_spec(s).1 <==> (
            match s {
                Stmt::Expr(Expr::Call(func, args)) => {
                    is_shell_func(func) && wrap_args_changed_cond(args)
                }
                _ => false,
            }
        ),
{
    match s {
        Stmt::Expr(Expr::Call(func, args)) => {
            if is_shell_func(func) {
                wrap_args_changed_iff(args);
            }
        }
        _ => {},
    }
}

// ── concrete pins: normalize_read ────────────────────────────────────

/// Building block for a shell-call statement with two arguments.
pub open spec fn read_stmt(func: Seq<char>, name: Seq<char>, words: Seq<Expr>) -> Stmt {
    Stmt::Expr(Expr::Call(func, seq![Arg::Str(name), Arg::Array(words)]))
}

pub proof fn read_pins()
    ensures
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'], seq!['r', 'e', 'a', 'd'], seq![Expr::Str(seq!['x'])],
        )) == Some(seq!['x']),
        normalize_read_spec(read_stmt(
            seq!['b', 'u', 'i', 'l', 't', 'i', 'n'],
            seq!['r', 'e', 'a', 'd'],
            seq![Expr::Str(seq!['v', 'a', 'r', '1'])],
        )) == Some(seq!['v', 'a', 'r', '1']),
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'], seq!['r', 'e', 'a', 'd'], seq![Expr::Str(seq!['-', 'p'])],
        )).is_none(),
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'], seq!['r', 'e', 'a', 'd'], seq![],
        )).is_none(),
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'],
            seq!['r', 'e', 'a', 'd'],
            seq![Expr::Str(seq!['a']), Expr::Str(seq!['b'])],
        )).is_none(),
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'], seq!['r', 'e', 'a', 'd'], seq![Expr::Other],
        )).is_none(),
        normalize_read_spec(read_stmt(
            seq!['e', 'x', 'e', 'c'], seq!['e', 'c', 'h', 'o'], seq![Expr::Str(seq!['x'])],
        )).is_none(),
        normalize_read_spec(read_stmt(
            seq!['e', 'v', 'a', 'l'], seq!['r', 'e', 'a', 'd'], seq![Expr::Str(seq!['x'])],
        )).is_none(),
        normalize_read_spec(Stmt::Other).is_none(),
        normalize_read_spec(Stmt::Expr(Expr::Other)).is_none(),
        normalize_read_spec(Stmt::Expr(Expr::Call(
            seq!['e', 'x', 'e', 'c'], seq![Arg::Other, Arg::Array(seq![Expr::Str(seq!['x'])])],
        ))).is_none(),
        normalize_read_spec(Stmt::Expr(Expr::Call(
            seq!['e', 'x', 'e', 'c'], seq![Arg::Str(seq!['r', 'e', 'a', 'd']), Arg::Other],
        ))).is_none(),
        normalize_read_spec(Stmt::Expr(Expr::Call(
            seq!['e', 'x', 'e', 'c'], seq![Arg::Str(seq!['r', 'e', 'a', 'd'])],
        ))).is_none(),
{
}

// ── concrete pins: cond_let ──────────────────────────────────────────

/// Building block for a condition call.
pub open spec fn cond_call(func: Seq<char>, name: Seq<char>, words: Seq<Expr>) -> Expr {
    Expr::Call(func, seq![Arg::Str(name), Arg::Array(words)])
}

pub proof fn cond_let_pins()
    ensures
        cond_let_spec(
            cond_call(seq!['e', 'x', 'e', 'c'], seq!['l', 'e', 't'], seq![Expr::Str(seq!['x'])]),
            true,
        ) == true,
        cond_let_spec(
            cond_call(seq!['b', 'u', 'i', 'l', 't', 'i', 'n'], seq!['l', 'e', 't'], seq![Expr::Str(seq!['x'])]),
            false,
        ) == false,
        cond_let_spec(
            cond_call(seq!['e', 'x', 'e', 'c'], seq!['e', 'c', 'h', 'o'], seq![Expr::Str(seq!['x'])]),
            true,
        ) == false,
        cond_let_spec(
            cond_call(seq!['e', 'v', 'a', 'l'], seq!['l', 'e', 't'], seq![Expr::Str(seq!['x'])]),
            true,
        ) == false,
        cond_let_spec(
            cond_call(seq!['e', 'x', 'e', 'c'], seq!['l', 'e', 't'], seq![]),
            true,
        ) == false,
        cond_let_spec(
            cond_call(
                seq!['e', 'x', 'e', 'c'],
                seq!['l', 'e', 't'],
                seq![Expr::Str(seq!['x']), Expr::Str(seq!['y'])],
            ),
            true,
        ) == false,
        cond_let_spec(
            cond_call(seq!['e', 'x', 'e', 'c'], seq!['l', 'e', 't'], seq![Expr::GetVar]),
            true,
        ) == false,
        cond_let_spec(
            Expr::Call(
                seq!['e', 'x', 'e', 'c'],
                seq![Arg::Str(seq!['l', 'e', 't']), Arg::Other],
            ),
            true,
        ) == false,
        cond_let_spec(Expr::Str(seq!['l', 'e', 't']), true) == false,
        cond_let_spec(Expr::Other, true) == false,
{
}

// ── concrete pins: wrap_unquoted_vars ────────────────────────────────

/// A shell call with the given argument list.
pub open spec fn wrap_call(func: Seq<char>, args: Seq<Arg>) -> Stmt {
    Stmt::Expr(Expr::Call(func, args))
}

pub proof fn wrap_pins()
    ensures
        // exec("e", [Str("cmd"), [GetVar, Other]]) → index 1 element 0 wrapped.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar, Expr::Other])],
        )).0 == wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::SplitGetVar, Expr::Other])],
        ),
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar, Expr::Other])],
        )).1 == true,
        // Already-wrapped split(getVar) is not a bare getVar: unchanged.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['b', 'u', 'i', 'l', 't', 'i', 'n'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::SplitGetVar])],
        )).1 == false,
        wrap_unquoted_vars_spec(wrap_call(
            seq!['b', 'u', 'i', 'l', 't', 'i', 'n'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::SplitGetVar])],
        )).0 == wrap_call(
            seq!['b', 'u', 'i', 'l', 't', 'i', 'n'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::SplitGetVar])],
        ),
        // A non-array at position 1 is untouched.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Str(seq!['x'])],
        )).1 == false,
        // Missing position 1 refuses.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c'])],
        )).1 == false,
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c'])],
        )).0 == wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c'])],
        ),
        // Non-shell function is untouched.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['p', 'r', 'i', 'n', 't'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar])],
        )).1 == false,
        wrap_unquoted_vars_spec(wrap_call(
            seq!['p', 'r', 'i', 'n', 't'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar])],
        )).0 == wrap_call(
            seq!['p', 'r', 'i', 'n', 't'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar])],
        ),
        // Non-call statements are untouched.
        wrap_unquoted_vars_spec(Stmt::Other).1 == false,
        wrap_unquoted_vars_spec(Stmt::Other).0 == Stmt::Other,
        wrap_unquoted_vars_spec(Stmt::Expr(Expr::Str(seq!['x']))).1 == false,
        // A second wrap finds nothing to change.
        wrap_unquoted_vars_spec(wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar, Expr::Other])],
        )).0).1 == false,
        // Two bare getVars both wrap.
        wrap_unquoted_vars_spec(wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::GetVar, Expr::GetVar])],
        )).0 == wrap_call(
            seq!['e', 'x', 'e', 'c'],
            seq![Arg::Str(seq!['c']), Arg::Array(seq![Expr::SplitGetVar, Expr::SplitGetVar])],
        ),
{
    assert(wrap_items(seq![Expr::GetVar, Expr::Other])
        =~= seq![Expr::SplitGetVar, Expr::Other]);
    assert(wrap_items(seq![Expr::SplitGetVar])
        =~= seq![Expr::SplitGetVar]);
    assert(wrap_items(seq![Expr::GetVar, Expr::GetVar])
        =~= seq![Expr::SplitGetVar, Expr::SplitGetVar]);
    wrap_call_with_array(
        seq!['e', 'x', 'e', 'c'],
        seq!['c'],
        seq![Expr::GetVar, Expr::Other],
    );
    wrap_call_with_array(
        seq!['b', 'u', 'i', 'l', 't', 'i', 'n'],
        seq!['c'],
        seq![Expr::SplitGetVar],
    );
    wrap_call_with_array(
        seq!['e', 'x', 'e', 'c'],
        seq!['c'],
        seq![Expr::GetVar, Expr::GetVar],
    );
    wrap_args_twice_no_change(seq![
        Arg::Str(seq!['c']),
        Arg::Array(seq![Expr::GetVar, Expr::Other]),
    ]);
}

fn main() {}

} // verus!
