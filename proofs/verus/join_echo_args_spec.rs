// PROOF OF THE REAL `join_echo_args`
// sh2perl/src/transforms/text_ops.rs
//
// `join_echo_args(args)` turns an `echo` argument list into one text
// expression:
//
//   * each argument is either a literal `Str`, a bare `Var`, a
//     `param`/`getVar` call, or an `Interpolate` whose parts are literals
//     and/or bare `Var` / `param` / `getVar` expressions;
//   * any other argument (or an interpolation with any other expression
//     part) refuses, so the original `echo` stays;
//   * accepted arguments are joined in order with ONE literal space, and
//     one trailing separator is dropped (`parts.pop()`);
//   * no arguments → the empty literal string;
//   * all parts literal → one `Str` with the joined text;
//   * exactly one part and it is an expression → that bare expression
//     (so `echo "$s"` stays the read, not an interpolation);
//   * otherwise → an `Interpolate` of the parts.
//
// The model takes the source argument shapes as `InArg` values and returns
// the output shape. Literal text is modelled as `Seq<char>`; expression
// leaves (`Var`, `param`, `getVar`) are tagged with their names.
//
// NOT MODELLED: the Rust `IrExpr` allocation/cloning, `String` vs `&str`,
// the empty-interpolation edge `IrExpr::Interpolate(vec![])` (which the
// source accepts and contributes no parts plus one dropped separator,
// handled here by the argument-contribution model), and downstream
// interpolation merging.

use vstd::prelude::*;

verus! {

/// An expression leaf accepted inside `echo` arguments.
pub enum E {
    Var(Seq<char>),
    Param(Seq<char>),
    GetVar(Seq<char>),
}

/// One part of an input interpolation.
pub enum InPart {
    Lit(Seq<char>),
    Var(Seq<char>),
    Param(Seq<char>),
    GetVar(Seq<char>),
    Other,
}

/// One argument as the source match sees it.
pub enum InArg {
    Str(Seq<char>),
    Var(Seq<char>),
    Param(Seq<char>),
    GetVar(Seq<char>),
    Interp(Seq<InPart>),
    Other,
}

/// One part of the flattened `parts` vector.
pub enum Part {
    Lit(Seq<char>),
    Expr(E),
}

/// The accepted output shape.
pub enum Out {
    Str(Seq<char>),
    Expr(E),
    Interp(Seq<Part>),
}

pub open spec fn space() -> Seq<char> {
    seq![' ']
}

pub open spec fn is_lit(p: Part) -> bool {
    match p {
        Part::Lit(_) => true,
        Part::Expr(_) => false,
    }
}

/// `IrExpr::Interpolate(interp)` flattening: literals and accepted
/// expression leaves, anything else refuses the whole call.
pub open spec fn flat_interp(ip: Seq<InPart>) -> Option<Seq<Part>>
    decreases ip.len()
{
    if ip.len() == 0 {
        Some(Seq::empty())
    } else {
        let head: Option<Seq<Part>> = match ip[0] {
            InPart::Lit(s) => Some(seq![Part::Lit(s)]),
            InPart::Var(s) => Some(seq![Part::Expr(E::Var(s))]),
            InPart::Param(s) => Some(seq![Part::Expr(E::Param(s))]),
            InPart::GetVar(s) => Some(seq![Part::Expr(E::GetVar(s))]),
            InPart::Other => None,
        };
        match head {
            None => None,
            Some(h) => match flat_interp(ip.skip(1)) {
                None => None,
                Some(t) => Some(h + t),
            },
        }
    }
}

/// One argument → its parts (no separator yet).
pub open spec fn flat_arg(a: InArg) -> Option<Seq<Part>> {
    match a {
        InArg::Str(s) => Some(seq![Part::Lit(s)]),
        InArg::Var(s) => Some(seq![Part::Expr(E::Var(s))]),
        InArg::Param(s) => Some(seq![Part::Expr(E::Param(s))]),
        InArg::GetVar(s) => Some(seq![Part::Expr(E::GetVar(s))]),
        InArg::Interp(ip) => flat_interp(ip),
        InArg::Other => None,
    }
}

/// The source's `for a in args { … parts.push(Lit(" ")) }` loop.
pub open spec fn raw_parts(args: Seq<InArg>) -> Option<Seq<Part>>
    decreases args.len()
{
    if args.len() == 0 {
        Some(Seq::empty())
    } else {
        match flat_arg(args[0]) {
            None => None,
            Some(h) => match raw_parts(args.skip(1)) {
                None => None,
                Some(t) => Some(h + seq![Part::Lit(space())] + t),
            },
        }
    }
}

/// `parts.pop()`: drop one trailing separator when the vector is non-empty.
pub open spec fn join_parts(args: Seq<InArg>) -> Option<Seq<Part>> {
    match raw_parts(args) {
        None => None,
        Some(r) => {
            if r.len() > 0 {
                Some(r.subrange(0, r.len() - 1))
            } else {
                Some(r)
            }
        }
    }
}

pub open spec fn all_lit(ps: Seq<Part>) -> bool
    decreases ps.len()
{
    if ps.len() == 0 {
        true
    } else {
        is_lit(ps[0]) && all_lit(ps.skip(1))
    }
}

pub open spec fn concat_lits(ps: Seq<Part>) -> Seq<char>
    decreases ps.len()
{
    if ps.len() == 0 {
        Seq::empty()
    } else {
        match ps[0] {
            Part::Lit(s) => s + concat_lits(ps.skip(1)),
            Part::Expr(_) => Seq::empty(),
        }
    }
}

/// The real `join_echo_args` decision.
pub open spec fn join_echo_args_spec(args: Seq<InArg>) -> Option<Out> {
    match join_parts(args) {
        None => None,
        Some(parts) => {
            if parts.len() == 0 {
                Some(Out::Str(Seq::empty()))
            } else if parts.len() == 1 {
                match parts[0] {
                    Part::Expr(e) => Some(Out::Expr(e)),
                    Part::Lit(s) => Some(Out::Str(s)),
                }
            } else if all_lit(parts) {
                Some(Out::Str(concat_lits(parts)))
            } else {
                Some(Out::Interp(parts))
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// If an argument refuses to flatten, the whole join refuses.
pub proof fn lemma_arg_none_refuses(args: Seq<InArg>, k: int)
    requires
        0 <= k < args.len(),
        flat_arg(args[k]).is_none(),
    ensures
        join_echo_args_spec(args).is_none(),
    decreases args.len(),
{
    if k == 0 {
        assert(raw_parts(args).is_none());
    } else {
        lemma_arg_none_refuses(args.skip(1), k - 1);
        assert(raw_parts(args.skip(1)).is_none());
        assert(raw_parts(args).is_none());
    }
}

/// A top-level `Other` argument always refuses.
pub proof fn other_arg_refuses(args: Seq<InArg>, k: int)
    requires
        0 <= k < args.len(),
        args[k] == InArg::Other,
    ensures
        join_echo_args_spec(args).is_none(),
{
    assert(flat_arg(args[k]).is_none());
    lemma_arg_none_refuses(args, k);
}

/// An interpolation whose parts flatten to `None` refuses the whole join.
pub proof fn interp_refuses(args: Seq<InArg>, k: int, ip: Seq<InPart>)
    requires
        0 <= k < args.len(),
        args[k] == InArg::Interp(ip),
        flat_interp(ip).is_none(),
    ensures
        join_echo_args_spec(args).is_none(),
{
    assert(flat_arg(args[k]).is_none());
    lemma_arg_none_refuses(args, k);
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(raw_parts, 3);
    // Empty list -> empty string.
    assert(join_echo_args_spec(Seq::empty()) == Some(Out::Str(Seq::empty())));

    // `echo "$s"` -> the bare variable read.
    assert(join_echo_args_spec(seq![InArg::Var(seq!['s'])])
        == Some(Out::Expr(E::Var(seq!['s']))));

    // `echo ${#x}` / `echo $#` stay bare param/getVar calls.
    assert(join_echo_args_spec(seq![InArg::Param(seq!['#'])])
        == Some(Out::Expr(E::Param(seq!['#']))));
    assert(join_echo_args_spec(seq![InArg::GetVar(seq!['#'])])
        == Some(Out::Expr(E::GetVar(seq!['#']))));
}

pub proof fn accepted_literal_pins() {
    reveal_with_fuel(raw_parts, 5);
    reveal_with_fuel(all_lit, 7);
    reveal_with_fuel(concat_lits, 7);
    // `echo a b` -> Str("a b").
    let ab = seq![InArg::Str(seq!['a']), InArg::Str(seq!['b'])];
    assert(join_parts(ab) == Some(seq![
        Part::Lit(seq!['a']), Part::Lit(space()), Part::Lit(seq!['b'])
    ]));
    assert(all_lit(join_parts(ab).unwrap()));
    assert(concat_lits(join_parts(ab).unwrap()) == seq!['a', ' ', 'b']);
    assert(join_echo_args_spec(ab) == Some(Out::Str(seq!['a', ' ', 'b'])));

    // `echo a "" b` keeps the middle empty word as an empty literal part.
    let aeb = seq![
        InArg::Str(seq!['a']), InArg::Str(Seq::empty()), InArg::Str(seq!['b'])
    ];
    assert(join_parts(aeb) == Some(seq![
        Part::Lit(seq!['a']), Part::Lit(space()),
        Part::Lit(Seq::empty()), Part::Lit(space()),
        Part::Lit(seq!['b'])
    ]));
    assert(all_lit(join_parts(aeb).unwrap()));
    assert(concat_lits(join_parts(aeb).unwrap()) == seq!['a', ' ', ' ', 'b']);
    assert(join_echo_args_spec(aeb) == Some(Out::Str(seq!['a', ' ', ' ', 'b'])));
}

pub proof fn accepted_interp_pins() {
    reveal_with_fuel(flat_interp, 4);
    reveal_with_fuel(raw_parts, 6);
    reveal_with_fuel(all_lit, 7);
    // `echo "x=$s"` -> Interpolate of literal, variable.
    let xs = seq![InArg::Interp(seq![
        InPart::Lit(seq!['x', '=']), InPart::Var(seq!['s'])
    ])];
    assert(join_parts(xs) == Some(seq![
        Part::Lit(seq!['x', '=']), Part::Expr(E::Var(seq!['s']))
    ]));
    assert(!all_lit(seq![
        Part::Lit(seq!['x', '=']), Part::Expr(E::Var(seq!['s']))
    ]));
    assert(join_echo_args_spec(xs) == Some(Out::Interp(seq![
        Part::Lit(seq!['x', '=']), Part::Expr(E::Var(seq!['s']))
    ])));

    // `echo a $s b` -> Interpolate of all three parts with spaces.
    let asb = seq![
        InArg::Str(seq!['a']), InArg::Var(seq!['s']), InArg::Str(seq!['b'])
    ];
    let ap = seq![
        Part::Lit(seq!['a']), Part::Lit(space()),
        Part::Expr(E::Var(seq!['s'])), Part::Lit(space()),
        Part::Lit(seq!['b'])
    ];
    assert(join_parts(asb) == Some(ap));
    assert(!all_lit(ap));
    assert(join_echo_args_spec(asb) == Some(Out::Interp(ap)));
}

// ── pins: refusals keep the original echo ─────────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(flat_interp, 5);
    reveal_with_fuel(raw_parts, 6);
    // A nested command substitution / arbitrary call / array splat is
    // `Other` at the top level and refuses.
    assert(join_echo_args_spec(seq![InArg::Other]).is_none());
    assert(join_echo_args_spec(seq![
        InArg::Str(seq!['a']), InArg::Other
    ]).is_none());
    assert(join_echo_args_spec(seq![
        InArg::Other, InArg::Var(seq!['s'])
    ]).is_none());

    // An interpolation with one non-literal/non-read expression part
    // refuses even when its other parts are fine.
    assert(join_echo_args_spec(seq![InArg::Interp(seq![
        InPart::Var(seq!['s']), InPart::Other
    ])]).is_none());
    assert(flat_arg(InArg::Interp(seq![InPart::Other])) == None);
}

fn main() {}

} // verus!
