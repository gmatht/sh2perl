// array_len_fold_semantics.rs — `array_len_fold.rs` restated over a small
// shIR node semantics, without naming bash.
//
// The node semantics (written here, self-contained):
//
//   Observable state  st : State  (a map from array names to element lists)
//   Expressions       e  : Expr
//     ParamSlice { hash_base, off, len, name_style, arity_ok }
//     ArrayLen   { name, name_style }
//     Other                                   (opaque to this fold)
//   Denotation        ⟦·⟧(st) : Expr -> Option<int>
//     ⟦ArrayLen(NAME)⟧(st) = Some(|st[NAME]|)   (element count)
//     ⟦ParamSlice{...}⟧(st) =
//         Some(|st[base]|)  when the shape IS the `#NAME[@]` count shape
//                           (hash_base = Some(base), base a plain ident,
//                            offset "@", length absent or literal "")
//         None              otherwise (not this node's meaning; never
//                            folded by this pass, so unconstrained)
//     ⟦Other⟧(st) = None
//   Observational equality:
//     lhs ≡ rhs  iff  for every state st,  ⟦lhs⟧(st) = ⟦rhs⟧(st).
//
// `None` is "not modelled / not this rewrite site", not a runtime value:
// the fold only ever replaces the Some-valued count shape, and every
// other node is returned unchanged. So the obligation is pointwise:
//
//   fold_preserves_denotation: ⟦fold(e)⟧(st) = ⟦e⟧(st)
//   fold_obs_equiv:            ⟦fold(e)⟧ = ⟦e⟧ observationally.
//
// What is modelled and what is NOT (checked against array_len_fold.rs):
//   - The Call node `param("slice", name, off[, len])` with literal Str
//     args, `arrayLen(name)`, and opaque Other for everything else;
//     traversal (`stmt`/`expr` recursion) is out of scope — each site is
//     an independent local rewrite.
//   - Guards: func == "param"; arity 3..=4; args[0] == "slice";
//     name has `#` prefix; base is a plain identifier
//     ([A-Za-z_][A-Za-z0-9_]*); offset slot is "@"; length slot absent
//     or literal "". `is_plain_ident` is an oracle over interned names
//     (the real check is a char-class scan).
//   - The name style is carried across unchanged (structural lemma, not
//     a runtime observable).
use vstd::prelude::*;

verus! {

// ---- the small node semantics ----

pub type Name = nat;

// Interned names 1..=100 model plain identifiers; 0 models everything
// else (`arr[@]`, `@`, `*`, positionals, dotted names, empty).
pub open spec fn is_plain_ident(n: Name) -> bool {
    1 <= n && n <= 100
}

// The store maps names to element sequences.
pub type Store = Map<Name, Seq<int>>;

pub open spec fn lookup(s: Store, n: Name) -> Seq<int> {
    if s.dom().contains(n) {
        s[n]
    } else {
        Seq::empty()
    }
}

pub enum Offset {
    At,
    OtherOff,
}

pub enum Length {
    Absent,
    Empty,
    OtherLen,
}

pub enum Expr {
    ParamSlice {
        hash_base: Option<Name>,
        off: Offset,
        len: Length,
        name_style: bool,
        arity_ok: bool,
    },
    ArrayLen { name: Name, name_style: bool },
    Other,
}

// The guard conjunction, mirroring fold() arm by arm.
pub open spec fn is_count_shape(e: Expr) -> bool {
    match e {
        Expr::ParamSlice { hash_base, off, len, arity_ok, .. } => {
            match hash_base {
                Some(base) => {
                    arity_ok
                        && is_plain_ident(base)
                        && off is At
                        && (len is Absent || len is Empty)
                },
                None => false,
            }
        },
        _ => false,
    }
}

// Per-node meaning over the observable state.
pub open spec fn den(e: Expr, s: Store) -> Option<int> {
    match e {
        Expr::ParamSlice { hash_base, off, len, arity_ok, .. } => {
            match hash_base {
                Some(base) => {
                    if arity_ok
                        && is_plain_ident(base)
                        && off is At
                        && (len is Absent || len is Empty)
                    {
                        Some(lookup(s, base).len() as int)
                    } else {
                        None
                    }
                },
                None => None,
            }
        },
        Expr::ArrayLen { name, .. } => Some(lookup(s, name).len() as int),
        Expr::Other => None,
    }
}

// Observational equality: same meaning in every observable state.
pub open spec fn obs_equiv(lhs: Expr, rhs: Expr) -> bool {
    forall|s: Store| den(lhs, s) == den(rhs, s)
}

// The fold, mirroring fold()'s early-return structure and guard order.
pub open spec fn fold(e: Expr) -> Expr {
    match e {
        Expr::ParamSlice {
            hash_base,
            off,
            len,
            name_style,
            arity_ok,
        } => {
            match hash_base {
                Some(base) => {
                    if arity_ok
                        && is_plain_ident(base)
                        && off is At
                        && (len is Absent || len is Empty)
                    {
                        Expr::ArrayLen { name: base, name_style }
                    } else {
                        e
                    }
                },
                None => e,
            }
        },
        _ => e,
    }
}

// ---- the obligations: rewrite preserves ⟦·⟧ from every state ----

proof fn fold_preserves_denotation(e: Expr, s: Store)
    ensures den(fold(e), s) == den(e, s),
{
    match e {
        Expr::ParamSlice {
            hash_base,
            off,
            len,
            name_style,
            arity_ok,
        } => {
            match hash_base {
                Some(base) => {
                    if arity_ok
                        && is_plain_ident(base)
                        && off is At
                        && (len is Absent || len is Empty)
                    {
                        assert(fold(e) == (Expr::ArrayLen {
                            name: base,
                            name_style,
                        }));
                        assert(den(e, s) == Some(lookup(s, base).len() as int));
                        assert(den(fold(e), s) == Some(lookup(s, base).len() as int));
                    } else {
                        assert(fold(e) == e);
                    }
                },
                None => assert(fold(e) == e),
            }
        },
        Expr::ArrayLen { .. } => assert(fold(e) == e),
        Expr::Other => assert(fold(e) == e),
    }
}

pub proof fn fold_obs_equiv(e: Expr)
    ensures obs_equiv(fold(e), e),
{
    assert forall|s: Store| den(fold(e), s) == den(e, s) by {
        fold_preserves_denotation(e, s);
    }
}

// The name style is preserved (the export round-trip is byte-stable).
pub open spec fn name_style_of(e: Expr) -> Option<bool> {
    match e {
        Expr::ParamSlice { name_style, .. } => Some(name_style),
        Expr::ArrayLen { name_style, .. } => Some(name_style),
        Expr::Other => None,
    }
}

proof fn fold_preserves_name_style(e: Expr)
    ensures name_style_of(fold(e)) == name_style_of(e),
{
    match e {
        Expr::ParamSlice {
            hash_base,
            off,
            len,
            name_style,
            arity_ok,
        } => {
            match hash_base {
                Some(base) => {
                    if arity_ok
                        && is_plain_ident(base)
                        && off is At
                        && (len is Absent || len is Empty)
                    {
                    } else {
                    }
                },
                None => {},
            }
        },
        Expr::ArrayLen { .. } => {},
        Expr::Other => {},
    }
}

// ---- Fidelity pins (mirror array_len_fold.rs's tests) ----

// `${#arr[@]}`, 4-arg form: folds to arrayLen(arr).
proof fn pin_four_arg_folds()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }) == (Expr::ArrayLen { name: 7nat, name_style: true }),
{
}

// Length slot absent (3-arg form): folds.
proof fn pin_three_arg_folds()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::Absent,
        name_style: false,
        arity_ok: true,
    }) == (Expr::ArrayLen { name: 7nat, name_style: false }),
{
}

// `${arr[@]}` (no `#`): a whole-LIST read, kept.
proof fn pin_plain_name_kept()
    ensures fold(Expr::ParamSlice {
        hash_base: None,
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }) == (Expr::ParamSlice {
        hash_base: None,
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }),
{
}

// `${#arr:2}` (numeric offset): a substring of the count, kept.
proof fn pin_numeric_offset_kept()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::OtherOff,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }) == (Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::OtherOff,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }),
{
}

// Non-empty length (`${#arr[@]:1}` shape): kept.
proof fn pin_non_empty_length_kept()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::OtherLen,
        name_style: true,
        arity_ok: true,
    }) == (Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::OtherLen,
        name_style: true,
        arity_ok: true,
    }),
{
}

// Non-identifier base (`arr[@]`-shaped, id 0): kept.
proof fn pin_non_ident_base_kept()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(0nat),
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }) == (Expr::ParamSlice {
        hash_base: Some(0nat),
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: true,
    }),
{
}

// 5-arg `(k)`-annotation form: arity refuses, kept.
proof fn pin_bad_arity_kept()
    ensures fold(Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: false,
    }) == (Expr::ParamSlice {
        hash_base: Some(7nat),
        off: Offset::At,
        len: Length::Empty,
        name_style: true,
        arity_ok: false,
    }),
{
}

// Any other expression node is untouched.
proof fn pin_other_kept()
    ensures fold(Expr::Other) == Expr::Other,
{
}

// Value check: the folded node counts elements from any store.
proof fn pin_folded_counts_elements(s: Store)
    ensures den(
        fold(Expr::ParamSlice {
            hash_base: Some(7nat),
            off: Offset::At,
            len: Length::Empty,
            name_style: true,
            arity_ok: true,
        }),
        s,
    ) == Some(lookup(s, 7nat).len() as int),
{
    fold_preserves_denotation(
        Expr::ParamSlice {
            hash_base: Some(7nat),
            off: Offset::At,
            len: Length::Empty,
            name_style: true,
            arity_ok: true,
        },
        s,
    );
}

fn main() {}

}
