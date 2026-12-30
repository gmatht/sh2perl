// PROOF OF THE REAL `try_normalize_construct_stmt` — Rust-target gate and
// `Declare { local: true }` lowering — sh2perl/src/transforms/text_ops.rs
//
// The function opens with two decisions modelled here:
//
// 1. THE RUST TARGET GATE. When the current target is `rs` or `rust`, the
//    `local`->assign normalisation is withheld (the Rust renderer binds and
//    types `local` declarations itself, and the function-arity probe reads
//    them):
//      * a statement `Declare { local: true, .. }` returns `None`;
//      * a statement `Expr(Call { func: "exec" | "builtin", args })` whose
//        first argument is `Str("local" | "declare" | "typeset")` returns
//        `None`;
//      * every other target or shape is not stopped by this gate.
//    The gate runs BEFORE any lowering, so on a Rust target the declaration
//    is never flattened. Target is modelled as `Target::{None, Rust, Other}`
//    (`is_rs_like` is true exactly for `Rust`); a shell call is modelled as
//    `Stmt::Call(func, args)` and a command keyword as `Arg::Str(name)`.
//
// 2. THE `Declare { local: true }` ARM. For every target that reaches it,
//    the declaration becomes `Some(Block(assigns))`:
//      * one `Assign` per declaration variable, in the ORIGINAL ORDER;
//      * the target is the plain variable name (no sigil, no indices);
//      * the value expression is `init` when present, else the empty
//        double-quoted string `Str("")`.
//    This is proved as the length law (`declare_assigns_len`), the index
//    law (`declare_assigns_var`), and the shared-value law
//    (`declare_assigns_expr`).
//
// OUTCOME MODEL. `Out::Refuse` is the function's `None` at the gate,
// `Out::DeclareBlock(assigns)` is the `Some(Block(..))` from the declaration
// arm, and `Out::Later` is the abstraction for every shape that falls
// through to the rest of the function (the `local`/`read`/`let` command arms
// are proved elsewhere). `refuses_iff_gate` proves the gate is exactly the
// refusal condition; `non_rs_lowers_local_declare` and
// `rs_target_refuses_local_declare` split the declaration case by target.
//
// NOT MODELLED: the command arms after the snippet, the Rust renderer's use
// of the declaration, `crate::transforms::target()`'s implementation, and
// runtime execution.

use vstd::prelude::*;

verus! {

/// The current target, abstracted to the only distinction the gate reads.
pub enum Target {
    /// No target is set (the historical embed/unit-test mode).
    None,
    /// `"rs"` or `"rust"`.
    Rust,
    /// Any other target name.
    Other,
}

/// One argument word of a statement-level call.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// The expression shapes the declaration arm preserves.
pub enum Expr {
    Str(Seq<char>),
    Other,
}

/// The statement shapes the gate and the declaration arm inspect.
pub enum Stmt {
    /// `IrStmt::Declare { vars, init, local: true }`; the payload is the
    /// variable names in declaration order and the optional initialiser.
    DeclareLocal(Seq<Seq<char>>, Option<Expr>),
    /// `IrStmt::Expr(IrExpr::Call { func, args })`; the payload is the
    /// function name and its arguments in order.
    Call(Seq<char>, Seq<Arg>),
    /// Any other statement (including a non-local `Declare`).
    Other,
}

/// One `Assign` emitted by the declaration arm.
pub struct Assign {
    pub var: Seq<char>,
    pub expr: Expr,
}

/// The result of the modelled head of `try_normalize_construct_stmt`.
pub enum Out {
    /// The function returned `None` at the Rust gate.
    Refuse,
    /// The declaration arm returned `Some(Block(assigns))`.
    DeclareBlock(Seq<Assign>),
    /// Any shape not decided by the gate or the declaration arm.
    Later,
}

// ── the target and command predicates ────────────────────────────────

/// `matches!(target.as_deref(), Some("rs") | Some("rust"))`.
pub open spec fn is_rs_like(t: Target) -> bool {
    match t {
        Target::Rust => true,
        Target::None => false,
        Target::Other => false,
    }
}

/// `func == "exec" || func == "builtin"`.
pub open spec fn is_shell_call(func: Seq<char>) -> bool {
    func == seq!['e', 'x', 'e', 'c'] || func == seq!['b', 'u', 'i', 'l', 't', 'i', 'n']
}

/// `matches!(n.as_str(), "local" | "declare" | "typeset")`.
pub open spec fn is_decl_keyword(n: Seq<char>) -> bool {
    n == seq!['l', 'o', 'c', 'a', 'l']
        || n == seq!['d', 'e', 'c', 'l', 'a', 'r', 'e']
        || n == seq!['t', 'y', 'p', 'e', 's', 'e', 't']
}

/// The first argument is a string naming a declaration keyword.
pub open spec fn first_arg_is_decl_keyword(args: Seq<Arg>) -> bool {
    args.len() > 0 && match args[0] {
        Arg::Str(n) => is_decl_keyword(n),
        Arg::Other => false,
    }
}

/// A shell call whose first argument is `local`, `declare` or `typeset`.
pub open spec fn is_rs_forbidden_call(func: Seq<char>, args: Seq<Arg>) -> bool {
    is_shell_call(func) && first_arg_is_decl_keyword(args)
}

/// The Rust gate's exact refusal condition.
pub open spec fn gate_refuses(t: Target, stmt: Stmt) -> bool {
    is_rs_like(t) && match stmt {
        Stmt::DeclareLocal(_, _) => true,
        Stmt::Call(func, args) => is_rs_forbidden_call(func, args),
        Stmt::Other => false,
    }
}

// ── the declaration arm's output ─────────────────────────────────────

/// The value expression: the initialiser, or the empty double-quoted string
/// when the declaration has no initialiser.
pub open spec fn init_or_default(init: Option<Expr>) -> Expr {
    match init {
        Some(e) => e,
        None => Expr::Str(Seq::empty()),
    }
}

/// The `Vec<IrStmt>` the declaration arm builds: one `Assign` per variable,
/// in declaration order, each carrying `init_or_default(init)`.
pub open spec fn declare_assigns(
    vars: Seq<Seq<char>>,
    init: Option<Expr>,
) -> Seq<Assign>
    decreases vars.len(),
{
    if vars.len() == 0 {
        Seq::empty()
    } else {
        let prefix = vars.subrange(0, vars.len() - 1);
        declare_assigns(prefix, init).push(
            Assign { var: vars[vars.len() - 1], expr: init_or_default(init) },
        )
    }
}

/// The modelled head of `try_normalize_construct_stmt`: gate first, then the
/// declaration arm, then the unmodelled remainder.
pub open spec fn try_normalize_construct_stmt_head(t: Target, stmt: Stmt) -> Out {
    if gate_refuses(t, stmt) {
        Out::Refuse
    } else {
        match stmt {
            Stmt::DeclareLocal(vars, init) =>
                Out::DeclareBlock(declare_assigns(vars, init)),
            _ => Out::Later,
        }
    }
}

// ── general laws: the gate ───────────────────────────────────────────

/// The result is `Refuse` exactly when the Rust gate fires.
pub proof fn refuses_iff_gate(t: Target, stmt: Stmt)
    ensures
        try_normalize_construct_stmt_head(t, stmt) == Out::Refuse
            <==> gate_refuses(t, stmt),
{
}

/// On a Rust-like target a local `Declare` is refused by the gate.
pub proof fn rs_target_refuses_local_declare(
    t: Target,
    vars: Seq<Seq<char>>,
    init: Option<Expr>,
)
    requires
        is_rs_like(t),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::DeclareLocal(vars, init))
            == Out::Refuse,
{
}

/// On any target other than Rust-like, a local `Declare` is lowered to the
/// block of assignments in declaration order.
pub proof fn non_rs_lowers_local_declare(
    t: Target,
    vars: Seq<Seq<char>>,
    init: Option<Expr>,
)
    requires
        !is_rs_like(t),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::DeclareLocal(vars, init))
            == Out::DeclareBlock(declare_assigns(vars, init)),
{
}

/// On a Rust-like target a shell call whose first argument is a declaration
/// keyword is refused by the gate.
pub proof fn rs_target_refuses_decl_call(
    t: Target,
    func: Seq<char>,
    args: Seq<Arg>,
)
    requires
        is_rs_like(t),
        is_shell_call(func),
        first_arg_is_decl_keyword(args),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::Call(func, args))
            == Out::Refuse,
{
}

/// On a non-Rust target that same call does NOT hit the gate; it falls
/// through to the later command arms.
pub proof fn non_rs_decl_call_falls_through(
    t: Target,
    func: Seq<char>,
    args: Seq<Arg>,
)
    requires
        !is_rs_like(t),
        is_shell_call(func),
        first_arg_is_decl_keyword(args),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::Call(func, args))
            == Out::Later,
{
}

/// A non-shell call is never refused by the Rust gate, whatever its first
/// argument.
pub proof fn non_shell_call_falls_through(
    t: Target,
    func: Seq<char>,
    args: Seq<Arg>,
)
    requires
        !is_shell_call(func),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::Call(func, args))
            == Out::Later,
{
}

/// A shell call whose first argument is not a declaration keyword is not
/// refused by the Rust gate.
pub proof fn non_keyword_call_falls_through(
    t: Target,
    func: Seq<char>,
    args: Seq<Arg>,
)
    requires
        is_shell_call(func),
        !first_arg_is_decl_keyword(args),
    ensures
        try_normalize_construct_stmt_head(t, Stmt::Call(func, args))
            == Out::Later,
{
}

/// Any other statement shape falls through, even on a Rust-like target.
pub proof fn other_stmt_falls_through(t: Target)
    ensures
        try_normalize_construct_stmt_head(t, Stmt::Other) == Out::Later,
{
}

// ── general laws: the declaration block ──────────────────────────────

/// One assignment per declared variable.
pub proof fn declare_assigns_len(vars: Seq<Seq<char>>, init: Option<Expr>)
    ensures
        declare_assigns(vars, init).len() == vars.len(),
    decreases vars.len(),
{
    if vars.len() == 0 {
        assert(declare_assigns(vars, init) =~= Seq::<Assign>::empty());
    } else {
        let prefix = vars.subrange(0, vars.len() - 1);
        declare_assigns_len(prefix, init);
        assert(declare_assigns(vars, init)
            == declare_assigns(prefix, init).push(
                Assign { var: vars[vars.len() - 1], expr: init_or_default(init) }));
        assert(prefix.len() == vars.len() - 1);
        assert(declare_assigns(prefix, init).len() == prefix.len());
    }
}

/// The assignment at each index targets the variable at the same index:
/// declaration order is preserved and no variable is dropped or renamed.
pub proof fn declare_assigns_var(
    vars: Seq<Seq<char>>,
    init: Option<Expr>,
    i: int,
)
    requires
        0 <= i < vars.len(),
    ensures
        declare_assigns(vars, init)[i].var == vars[i],
    decreases vars.len(),
{
    let prefix = vars.subrange(0, vars.len() - 1);
    let base = declare_assigns(prefix, init);
    let last = Assign { var: vars[vars.len() - 1], expr: init_or_default(init) };
    declare_assigns_len(prefix, init);
    assert(base.len() == prefix.len());
    assert(prefix.len() == vars.len() - 1);
    assert(declare_assigns(vars, init) == base.push(last));
    if i == vars.len() - 1 {
        assert(base.push(last)[i] == last);
        assert(last.var == vars[i]);
    } else {
        declare_assigns_var(prefix, init, i);
        assert(i < base.len());
        assert(base.push(last)[i] == base[i]);
        assert(prefix[i] == vars[i]);
    }
}

/// Every assignment carries the same value expression: the initialiser when
/// present, otherwise the empty double-quoted string.
pub proof fn declare_assigns_expr(
    vars: Seq<Seq<char>>,
    init: Option<Expr>,
    i: int,
)
    requires
        0 <= i < vars.len(),
    ensures
        declare_assigns(vars, init)[i].expr == init_or_default(init),
    decreases vars.len(),
{
    let prefix = vars.subrange(0, vars.len() - 1);
    let base = declare_assigns(prefix, init);
    let last = Assign { var: vars[vars.len() - 1], expr: init_or_default(init) };
    declare_assigns_len(prefix, init);
    assert(base.len() == prefix.len());
    assert(prefix.len() == vars.len() - 1);
    assert(declare_assigns(vars, init) == base.push(last));
    if i == vars.len() - 1 {
        assert(base.push(last)[i] == last);
    } else {
        declare_assigns_expr(prefix, init, i);
        assert(i < base.len());
        assert(base.push(last)[i] == base[i]);
    }
}

/// An empty declaration lowers to an empty block.
pub proof fn empty_declare_is_empty_block(init: Option<Expr>)
    ensures
        declare_assigns(Seq::<Seq<char>>::empty(), init).len() == 0,
{
    assert(declare_assigns(Seq::<Seq<char>>::empty(), init)
        =~= Seq::<Assign>::empty());
}

// ── pins: gate shapes ────────────────────────────────────────────────

pub proof fn gate_pins() {
    let local: Seq<char> = seq!['l', 'o', 'c', 'a', 'l'];
    let declare: Seq<char> = seq!['d', 'e', 'c', 'l', 'a', 'r', 'e'];
    let typeset: Seq<char> = seq!['t', 'y', 'p', 'e', 's', 'e', 't'];
    let exec: Seq<char> = seq!['e', 'x', 'e', 'c'];
    let builtin: Seq<char> = seq!['b', 'u', 'i', 'l', 't', 'i', 'n'];
    let echo: Seq<char> = seq!['e', 'c', 'h', 'o'];

    // Target classification.
    assert(is_rs_like(Target::Rust));
    assert(!is_rs_like(Target::None));
    assert(!is_rs_like(Target::Other));

    // The three declaration keywords.
    assert(is_decl_keyword(local));
    assert(is_decl_keyword(declare));
    assert(is_decl_keyword(typeset));
    assert(echo.len() == 4);
    assert(!is_decl_keyword(echo));
    assert(seq!['l', 'o', 'c', 'a'].len() == 4);
    assert(local.len() == 5);
    assert(declare.len() == 7);
    assert(typeset.len() == 7);
    assert(seq!['d', 'e', 'c', 'l', 'a', 'r', 'e'].len() == 7);
    assert(seq!['t', 'y', 'p', 'e', 's', 'e', 't'].len() == 7);
    assert(!is_decl_keyword(seq!['l', 'o', 'c', 'a']));
    assert(!is_decl_keyword(seq!['d', 'e', 'c', 'l', 'a', 'r']));

    // Local Declare: refused on Rust, lowered elsewhere.
    let d: Stmt = Stmt::DeclareLocal(seq![seq!['a']], None);
    assert(try_normalize_construct_stmt_head(Target::Rust, d) == Out::Refuse);
    assert(try_normalize_construct_stmt_head(Target::None, d)
        == Out::DeclareBlock(declare_assigns(seq![seq!['a']], None)));
    assert(try_normalize_construct_stmt_head(Target::Other, d)
        == Out::DeclareBlock(declare_assigns(seq![seq!['a']], None)));

    // exec/builtin local/declare/typeset: refused on Rust, falls through
    // on another target.
    let call_local = Stmt::Call(exec, seq![Arg::Str(local), Arg::Other]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_local)
        == Out::Refuse);
    assert(try_normalize_construct_stmt_head(Target::Other, call_local)
        == Out::Later);
    let call_declare = Stmt::Call(builtin, seq![Arg::Str(declare)]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_declare)
        == Out::Refuse);
    assert(try_normalize_construct_stmt_head(Target::None, call_declare)
        == Out::Later);
    let call_typeset = Stmt::Call(exec, seq![Arg::Str(typeset)]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_typeset)
        == Out::Refuse);

    // Non-shell calls, non-keyword arguments, and empty argv are not
    // refused by the gate.
    let call_other_func = Stmt::Call(echo, seq![Arg::Str(local)]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_other_func)
        == Out::Later);
    let call_other_arg = Stmt::Call(exec, seq![Arg::Str(echo)]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_other_arg)
        == Out::Later);
    let call_nonstr_arg = Stmt::Call(exec, seq![Arg::Other]);
    assert(try_normalize_construct_stmt_head(Target::Rust, call_nonstr_arg)
        == Out::Later);
    let call_no_arg = Stmt::Call(exec, Seq::empty());
    assert(try_normalize_construct_stmt_head(Target::Rust, call_no_arg)
        == Out::Later);

    // Any other statement falls through on every target.
    assert(try_normalize_construct_stmt_head(Target::Rust, Stmt::Other)
        == Out::Later);
    assert(try_normalize_construct_stmt_head(Target::None, Stmt::Other)
        == Out::Later);
}

// ── pins: declaration lowering ───────────────────────────────────────

pub proof fn declare_pins() {
    let vars: Seq<Seq<char>> = seq![seq!['a'], seq!['b', 'c'], seq!['x', '_', '1']];
    let init: Option<Expr> = Some(Expr::Str(seq!['v', 'a', 'l']));

    declare_assigns_len(vars, init);
    assert(declare_assigns(vars, init).len() == 3);
    declare_assigns_var(vars, init, 0);
    declare_assigns_var(vars, init, 1);
    declare_assigns_var(vars, init, 2);
    declare_assigns_expr(vars, init, 0);
    declare_assigns_expr(vars, init, 1);
    declare_assigns_expr(vars, init, 2);
    let assigns = declare_assigns(vars, init);
    assert(assigns.len() == 3);
    assert(assigns[0].var == seq!['a']);
    assert(assigns[1].var == seq!['b', 'c']);
    assert(assigns[2].var == seq!['x', '_', '1']);
    // The same initialiser expression is copied to every assignment.
    assert(assigns[0].expr == Expr::Str(seq!['v', 'a', 'l']));
    assert(assigns[1].expr == Expr::Str(seq!['v', 'a', 'l']));
    assert(assigns[2].expr == Expr::Str(seq!['v', 'a', 'l']));

    // No initialiser: every assignment gets the empty double-quoted string.
    let none: Option<Expr> = None;
    assert(init_or_default(none) == Expr::Str(Seq::empty()));
    declare_assigns_len(vars, none);
    declare_assigns_var(vars, none, 0);
    declare_assigns_var(vars, none, 1);
    declare_assigns_var(vars, none, 2);
    declare_assigns_expr(vars, none, 0);
    declare_assigns_expr(vars, none, 1);
    declare_assigns_expr(vars, none, 2);
    let assigns_none = declare_assigns(vars, none);
    assert(assigns_none.len() == 3);
    assert(assigns_none[0].var == seq!['a']);
    assert(assigns_none[1].var == seq!['b', 'c']);
    assert(assigns_none[2].var == seq!['x', '_', '1']);
    assert(assigns_none[0].expr == Expr::Str(Seq::empty()));
    assert(assigns_none[1].expr == Expr::Str(Seq::empty()));
    assert(assigns_none[2].expr == Expr::Str(Seq::empty()));

    // A non-Str initialiser is preserved as itself.
    let other: Option<Expr> = Some(Expr::Other);
    declare_assigns_len(vars, other);
    declare_assigns_expr(vars, other, 0);
    assert(declare_assigns(vars, other)[0].expr == Expr::Other);

    // Empty declaration has no assignments.
    empty_declare_is_empty_block(init);
    assert(declare_assigns(Seq::<Seq<char>>::empty(), init).len() == 0);

    // Single-variable declaration on a non-Rust target: exact block shape.
    let one_vars: Seq<Seq<char>> = seq![seq!['v']];
    let one: Stmt = Stmt::DeclareLocal(one_vars, none);
    assert(try_normalize_construct_stmt_head(Target::Other, one)
        == Out::DeclareBlock(declare_assigns(one_vars, none)));
    assert(try_normalize_construct_stmt_head(Target::Rust, one) == Out::Refuse);
}

fn main() {}

} // verus!
