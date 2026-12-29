// REAL-CODE PROOF of `src/transforms/text_filter_lift.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `op_path_ok`, `escape_ok`, `delim_ok` and `count_arg` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `proof!` blocks in the shipped file are erased under the
//     normal build.
//   * The `ir`, `shir_nodes` and `transforms` modules below are STUBS of the
//     IR/node/registry surface this transform file touches.
//   * `lift_stmt`, `finish`, `producer`, `filter`, `argv`, `unescape`'s byte
//     construction and the statement walk (`transform`, `walk_stmt`) use std
//     collections and `format!`; they are outside this proof slice.
//
// PROVED (for every string / argument list):
//   * `op_path_ok(s)` is true iff `s` is non-empty and no character is `;`
//     (spec `spec_op_path_ok`).
//   * `escape_ok(s)` is true iff every backslash in `s` begins one of
//     `\n \t \r \\` and no backslash is left dangling
//     (spec `spec_escapes_ok`); `unescape` now calls this scan first, so the
//     conversion's accepted language is exactly that spec.
//   * `delim_ok(d)` is true iff `d` is exactly one character and it is not
//     `;` (spec `spec_delim_ok`).
//   * `count_arg(args)` implements the `head`/`tail` count grammar
//     (`-N` or `-n N`, positive): the accepted cases are exactly
//     `spec_count_arg`, and the `+`-prefixed `-n +N` and non-positive forms
//     are refused. `parse::<i64>` and `strip_prefix` are external helpers
//     with uninterpreted specs (`spec_parse_i64`).
//   * `has_plus_prefix(s)` is true iff `s` starts with `+`.
//   * Fidelity pins mirror the pass's accepted/refused shapes: a `;` path is
//     refused, the four escapes are accepted and an unknown escape is
//     refused, a multi-character delimiter and `;` delimiter are refused.
//
// SOURCE EDITS (semantics-preserving):
//   * `op_path_ok` scans collected chars instead of `str::contains(';')`.
//   * `escape_ok` is extracted from `unescape`'s scan (same four escapes, same
//     dangling-backslash refusal); `unescape` returns early on its false.
//   * `delim_ok` replaces the cut delimiter test; it is true in the same cases
//     as `count() != 1 || contains(';')` being false.
//   * `count_arg`, `parse_dash_count`, `parse_plain_count`, `has_plus_prefix`,
//     `is_n_flag` are extracted from the `head | tail` arm; the accepted args
//     and the `n < 1` refusal are unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_parse_i64` is uninterpreted (`str::parse::<i64>` is external), and
//     `is_n_flag` is `external_body` with the `-n` view equality as its spec
//     (the exec `String` comparison is not bridged to the string view);
//   * the vstd specs for String/str/Vec/char primitives;
//   * the stub `ir`/`shir_nodes`/`transforms` types stand for the real ones;
//   * the dispatch in `producer`/`filter`, the op formatting, the argv shape
//     check (`argv`), `finish`'s stage loop, and the statement walk are out of
//     this proof slice; semantic soundness is the standalone model's law in
//     `proofs/verus/text_filter_lift.rs`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/text_filter_lift_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
pub enum StrStyle {
    DoubleQuoted,
    SingleQuoted,
    Raw,
}

pub struct IrRedirect {
    pub fd: Option<u32>,
    pub mode: String,
    pub target: IrExpr,
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub struct IrExcept {
    pub body: Vec<IrStmt>,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Call { func: String, args: Vec<IrExpr> },
    Array(Vec<IrExpr>),
    Arrow(Vec<IrStmt>),
    Ext(Box<crate::shir_nodes::TextFilter>),
    Other,
}

impl Clone for IrExpr {
    fn clone(&self) -> Self {
        unimplemented!()
    }
}

pub enum IrStmt {
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    For { iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Function {
        name: String,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<IrExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Pipeline { stages: Vec<Vec<IrStmt>>, capture: Option<IrExpr> },
    Expr(IrExpr),
    Other,
}

impl Clone for IrStmt {
    fn clone(&self) -> Self {
        unimplemented!()
    }
}
}

pub mod shir_nodes {
use crate::ir::IrExpr;

pub struct TextFilter {
    pub src: IrExpr,
    pub ops: String,
}
}

pub mod transforms {
pub fn target() -> Option<String> {
    None
}

pub fn set_target(_t: Option<&str>) {}

pub mod planner {
    pub fn node_manifest(_target: &str) -> &'static [&'static str] {
        &[]
    }
}
}

verus! {

// ---- string predicates ------------------------------------------------------

pub open spec fn spec_op_path_ok(s: Seq<char>) -> bool {
    s.len() > 0 && forall|j: int| 0 <= j < s.len() ==> s[j] != ';'
}

pub open spec fn spec_escapes_from(w: Seq<char>, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() {
        true
    } else if w[i] != '\\' {
        spec_escapes_from(w, i + 1)
    } else if i + 1 >= w.len() {
        false
    } else if w[i + 1] == 'n' || w[i + 1] == 't'
        || w[i + 1] == 'r' || w[i + 1] == '\\'
    {
        spec_escapes_from(w, i + 2)
    } else {
        false
    }
}

pub open spec fn spec_escapes_ok(w: Seq<char>) -> bool {
    spec_escapes_from(w, 0)
}

pub open spec fn spec_delim_ok(d: Seq<char>) -> bool {
    d.len() == 1 && d[0] != ';'
}

// ---- head/tail count grammar -----------------------------------------------

pub uninterp spec fn spec_parse_i64(s: Seq<char>) -> Option<int>;

pub open spec fn spec_map_opt_i64(r: Option<i64>) -> Option<int> {
    match r {
        Some(v) => Some(v as int),
        None => None,
    }
}

pub open spec fn spec_dash_num(s: Seq<char>) -> Option<int> {
    if s.len() >= 1 && s[0] == '-' {
        spec_parse_i64(s.subrange(1, s.len() as int))
    } else {
        None
    }
}

pub open spec fn spec_has_plus_prefix(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '+'
}

pub open spec fn spec_count_arg(args: Seq<String>) -> Option<int> {
    if args.len() == 1 {
        match spec_dash_num(args[0]@) {
            Some(n) => if n >= 1 { Some(n) } else { None },
            None => None,
        }
    } else if args.len() == 2 && args[0]@ == seq!['-', 'n'] {
        if spec_has_plus_prefix(args[1]@) {
            None
        } else {
            match spec_parse_i64(args[1]@) {
                Some(n) => if n >= 1 { Some(n) } else { None },
                None => None,
            }
        }
    } else {
        None
    }
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_op_path_ok() {
    let empty: Seq<char> = Seq::empty();
    let plain: Seq<char> = seq!['f'];
    let semi: Seq<char> = seq!['a', ';', 'b'];
    assert(!spec_op_path_ok(empty));
    assert(spec_op_path_ok(plain)) by {
        assert(plain.len() == 1);
        assert forall|j: int| 0 <= j < plain.len()
            implies plain[j] != ';' by {
            assert(j == 0);
            assert(plain[0] == 'f');
        };
    };
    assert(!spec_op_path_ok(semi)) by {
        assert(semi.len() == 3);
        assert(semi[1] == ';');
    };
    let only_semi: Seq<char> = seq![';'];
    assert(!spec_op_path_ok(only_semi)) by {
        assert(only_semi.len() == 1);
        assert(only_semi[0] == ';');
    };
}

proof fn pin_escape_sequences() {
    let nl = seq!['\\', 'n'];
    let tab = seq!['\\', 't'];
    let cr = seq!['\\', 'r'];
    let bs = seq!['\\', '\\'];
    let bad = seq!['\\', 'q'];
    let dangling = seq!['\\'];
    assert(spec_escapes_from(nl, 0) == spec_escapes_from(nl, 2)) by {
        assert(nl.len() == 2);
        assert(nl[0] == '\\');
        assert(nl[1] == 'n');
    };
    assert(spec_escapes_from(nl, 2)) by {
        assert(nl.len() == 2);
    };
    assert(spec_escapes_from(tab, 0) == spec_escapes_from(tab, 2)) by {
        assert(tab.len() == 2);
        assert(tab[0] == '\\');
        assert(tab[1] == 't');
    };
    assert(spec_escapes_from(tab, 2)) by {
        assert(tab.len() == 2);
    };
    assert(spec_escapes_from(cr, 0) == spec_escapes_from(cr, 2)) by {
        assert(cr.len() == 2);
        assert(cr[0] == '\\');
        assert(cr[1] == 'r');
    };
    assert(spec_escapes_from(cr, 2)) by {
        assert(cr.len() == 2);
    };
    assert(spec_escapes_from(bs, 0) == spec_escapes_from(bs, 2)) by {
        assert(bs.len() == 2);
        assert(bs[0] == '\\');
        assert(bs[1] == '\\');
    };
    assert(spec_escapes_from(bs, 2)) by {
        assert(bs.len() == 2);
    };
    assert(!spec_escapes_from(bad, 0)) by {
        assert(bad.len() == 2);
        assert(bad[0] == '\\');
        assert(bad[1] == 'q');
        assert(!(bad[1] == 'n' || bad[1] == 't' || bad[1] == 'r' || bad[1] == '\\'));
    };
    assert(!spec_escapes_from(dangling, 0)) by {
        assert(dangling.len() == 1);
        assert(dangling[0] == '\\');
    };
    assert(spec_escapes_ok(nl));
    assert(spec_escapes_ok(tab));
    assert(spec_escapes_ok(cr));
    assert(spec_escapes_ok(bs));
    assert(!spec_escapes_ok(bad));
    assert(!spec_escapes_ok(dangling));
}

proof fn pin_delim() {
    let colon: Seq<char> = seq![':'];
    let bad: Seq<char> = seq![';'];
    let two: Seq<char> = seq![':', ':'];
    let empty: Seq<char> = Seq::empty();
    assert(spec_delim_ok(colon)) by {
        assert(colon.len() == 1);
        assert(colon[0] == ':');
    };
    assert(!spec_delim_ok(bad)) by {
        assert(bad.len() == 1);
        assert(bad[0] == ';');
    };
    assert(!spec_delim_ok(two)) by {
        assert(two.len() == 2);
    };
    assert(!spec_delim_ok(empty)) by {
        assert(empty.len() == 0);
    };
}

proof fn pin_plus_prefix() {
    let plus: Seq<char> = seq!['+', '2'];
    let minus: Seq<char> = seq!['-', '2'];
    let empty: Seq<char> = Seq::empty();
    assert(spec_has_plus_prefix(plus)) by {
        assert(plus.len() == 2);
        assert(plus[0] == '+');
    };
    assert(!spec_has_plus_prefix(minus)) by {
        assert(minus.len() == 2);
        assert(minus[0] == '-');
    };
    assert(!spec_has_plus_prefix(empty)) by {
        assert(empty.len() == 0);
    };
}

} // verus!

#[path = "../../src/transforms/text_filter_lift.rs"]
mod real;

fn main() {}
