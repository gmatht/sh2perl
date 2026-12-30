// REAL-CODE PROOF of `src/transforms/dead_fn_elim.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `is_dead_function`, `stmts_bodies`, and `collect_identifiers`
// bodies carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts, so
// Verus checks them on the shipped source.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It is an abstraction of the real
//     IR types.
//   * The recursive collectors (`collect_function_names`,
//     `collect_str_literals`, `prune`, `collect_stmt_strs`,
//     `collect_expr_strs`) and `transform` are not verified here. This proof
//     covers the removal test, the statement-body walker surface, and the
//     raw case-pattern identifier scan.
//
// PROVED (for every statement / string):
//   * `is_dead_function(st, dead)` is true iff `st` is a `Function` whose
//     name occurs in `dead` (compared as string contents).
//   * `stmts_bodies(st)` returns, in order, exactly the nested statement
//     bodies the walkers visit: `If` then/elsif-bodies/else; `For`, `While`,
//     `DoWhile` body; `ForInit` init/step/body; `Case` clause bodies;
//     `Subshell`/`Block`/`Background`/`Redirect` inner; `Try`
//     body/except-bodies/else/finally; every other form none.
//   * `collect_identifiers(s)` returns exactly the maximal identifier runs
//     `[A-Za-z_][A-Za-z0-9_]*` of `s`, in order (view equality
//     `spec_views(r@) == spec_identifiers(s@)`).
//
// SOURCE EDITS (semantics-preserving):
//   * `transform` passes the already-collected `dead: Vec<String>` slice to
//     `is_dead_function`/`prune` instead of building a `HashSet<&str>`;
//     `is_dead_function` tests membership with a linear scan over that
//     slice, and `prune` takes `&[String]`.
//   * `collect_identifiers` returns `Vec<String>` (its single caller inserts
//     each returned name into its `HashSet<String>`) and scans the chars of
//     the string, building each identifier with `String::push`; the emitted
//     identifier strings are unchanged.
//   * `is_dead_function` compares `as_str()` contents; the `IrStmt` match is
//     let-else.
//
// TRUSTED BOUNDARY (not proved here):
//   * `assume_specification` entries below for `char::is_ascii_alphabetic`
//     and `char::is_ascii_alphanumeric` (standard library behaviour);
//   * the vstd specs for String/Vec/char primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`;
//   * value/trace equivalence of eliminating a never-literal-named function
//     is the standalone model's law in `proofs/verus/dead_fn_elim.rs`
//     (`elim_sound`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/dead_fn_elim_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub struct AssignTarget {
    pub var: String,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr> },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    ArrayComp { iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Object(Vec<(String, IrExpr)>),
    Call { func: String, args: Vec<IrExpr> },
}

pub enum IrStmt {
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Output { value: IrExpr, newline: bool, target: Option<String> },
    Expr(IrExpr),
    Assign { targets: Vec<AssignTarget>, expr: IrExpr },
    Declare { init: Option<IrExpr>, local: bool },
    DeclareArray { elements: Vec<IrExpr> },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Exec { cmd: IrExpr, args: Vec<IrExpr> },
    Subshell(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrExpr> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
}

} // verus!
}

verus! {

// ---- characters ----------------------------------------------------------

pub open spec fn spec_is_alpha(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z')
}

pub open spec fn spec_is_alnum(c: char) -> bool {
    spec_is_alpha(c) || ('0' <= c && c <= '9')
}

pub assume_specification[ char::is_ascii_alphabetic ](c: &char) -> (r: bool)
    ensures r == spec_is_alpha(*c);

pub assume_specification[ char::is_ascii_alphanumeric ](c: &char) -> (r: bool)
    ensures r == spec_is_alnum(*c);

// ---- the removal decision -------------------------------------------------

pub open spec fn spec_is_function(st: &ir::IrStmt) -> bool {
    match st {
        ir::IrStmt::Function { .. } => true,
        _ => false,
    }
}

pub open spec fn spec_name_of(st: &ir::IrStmt) -> Seq<char> {
    match st {
        ir::IrStmt::Function { name, .. } => name@,
        _ => Seq::empty(),
    }
}

pub open spec fn spec_dead_has(dead: Seq<String>, name: Seq<char>, i: int) -> bool
    decreases dead.len() - i,
{
    if i >= dead.len() {
        false
    } else if dead[i]@ == name {
        true
    } else {
        spec_dead_has(dead, name, i + 1)
    }
}

pub open spec fn spec_is_dead_function(st: &ir::IrStmt, dead: Seq<String>) -> bool {
    spec_is_function(st) && spec_dead_has(dead, spec_name_of(st), 0)
}

proof fn lemma_dead_has_from(dead: Seq<String>, name: Seq<char>, start: int, i: int)
    requires
        start <= i < dead.len(),
        dead[i]@ == name,
    ensures spec_dead_has(dead, name, start),
    decreases i - start,
{
    reveal_with_fuel(spec_dead_has, 2);
    if start == i {
        assert(dead[start]@ == name);
    } else {
        if dead[start]@ == name {
        } else {
            lemma_dead_has_from(dead, name, start + 1, i);
        }
    }
}

proof fn lemma_dead_has_none(dead: Seq<String>, name: Seq<char>, start: int)
    requires
        0 <= start <= dead.len(),
        forall|j: int| start <= j < dead.len() ==> dead[j]@ != name,
    ensures !spec_dead_has(dead, name, start),
    decreases dead.len() - start,
{
    reveal_with_fuel(spec_dead_has, 2);
    if start < dead.len() {
        assert(dead[start]@ != name);
        lemma_dead_has_none(dead, name, start + 1);
    }
}

// ---- the statement-body walker surface -----------------------------------

pub open spec fn spec_elsif_body(e: (ir::IrExpr, Vec<ir::IrStmt>)) -> Seq<ir::IrStmt> {
    let (_, b) = e;
    b@
}

pub open spec fn spec_case_body(c: ir::IrCaseClause) -> Seq<ir::IrStmt> {
    c.body@
}

pub open spec fn spec_except_body(e: ir::TryExcept) -> Seq<ir::IrStmt> {
    e.body@
}

pub open spec fn spec_elsif_bodies(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
) -> Seq<Seq<ir::IrStmt>>
    decreases elsifs.len(),
{
    if elsifs.len() == 0 {
        Seq::empty()
    } else {
        let (_, b) = elsifs[0];
        seq![b@].add(spec_elsif_bodies(elsifs.drop_first()))
    }
}

pub open spec fn spec_case_bodies(clauses: Seq<ir::IrCaseClause>) -> Seq<Seq<ir::IrStmt>>
    decreases clauses.len(),
{
    if clauses.len() == 0 {
        Seq::empty()
    } else {
        seq![clauses[0].body@].add(spec_case_bodies(clauses.drop_first()))
    }
}

pub open spec fn spec_except_bodies(excepts: Seq<ir::TryExcept>) -> Seq<Seq<ir::IrStmt>>
    decreases excepts.len(),
{
    if excepts.len() == 0 {
        Seq::empty()
    } else {
        seq![excepts[0].body@].add(spec_except_bodies(excepts.drop_first()))
    }
}

pub open spec fn spec_stmts_bodies(st: ir::IrStmt) -> Seq<Seq<ir::IrStmt>> {
    match st {
        ir::IrStmt::If { then, elsifs, else_, .. } =>
            seq![then@].add(spec_elsif_bodies(elsifs@)).push(else_@),
        ir::IrStmt::For { body, .. }
        | ir::IrStmt::While { body, .. }
        | ir::IrStmt::DoWhile { body, .. } => seq![body@],
        ir::IrStmt::ForInit { init, step, body, .. } => seq![init@, step@, body@],
        ir::IrStmt::Case { clauses, .. } => spec_case_bodies(clauses@),
        ir::IrStmt::Subshell(b)
        | ir::IrStmt::Block(b)
        | ir::IrStmt::Background(b)
        | ir::IrStmt::Redirect { inner: b, .. } => seq![b@],
        ir::IrStmt::Try { body, excepts, else_body, finally_body } =>
            seq![body@]
                .add(spec_except_bodies(excepts@))
                .push(else_body@)
                .push(finally_body@),
        _ => Seq::empty(),
    }
}

// ---- case-pattern identifier scan ----------------------------------------

pub open spec fn spec_ident_go(s: Seq<char>, i: int, cur: Seq<char>) -> Seq<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        if cur.len() == 0 { Seq::empty() } else { seq![cur] }
    } else {
        let c = s[i];
        if spec_is_alpha(c) || c == '_' {
            spec_ident_go(s, i + 1, cur.push(c))
        } else if cur.len() > 0 && (spec_is_alnum(c) || c == '_') {
            spec_ident_go(s, i + 1, cur.push(c))
        } else if cur.len() == 0 {
            spec_ident_go(s, i + 1, cur)
        } else {
            seq![cur].add(spec_ident_go(s, i + 1, Seq::empty()))
        }
    }
}

pub open spec fn spec_identifiers(s: Seq<char>) -> Seq<Seq<char>> {
    spec_ident_go(s, 0, Seq::empty())
}

pub open spec fn spec_views(v: Seq<String>) -> Seq<Seq<char>>
    decreases v.len(),
{
    if v.len() == 0 {
        Seq::empty()
    } else {
        seq![v[0]@].add(spec_views(v.drop_first()))
    }
}

proof fn lemma_elsif_bodies_prefix(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    v: Seq<&Vec<ir::IrStmt>>,
)
    requires
        v.len() == elsifs.len(),
        forall|k: int| 0 <= k < elsifs.len() ==> v[k]@ == spec_elsif_body(elsifs[k]),
    ensures
        spec_elsif_bodies(elsifs).len() == v.len(),
        forall|k: int| 0 <= k < v.len() ==> v[k]@ == spec_elsif_bodies(elsifs)[k],
    decreases elsifs.len(),
{
    if elsifs.len() == 0 {
        reveal_with_fuel(spec_elsif_bodies, 2);
    } else {
        let (_, b0) = elsifs[0];
        assert(v[0]@ == b0@);
        assert(v.drop_first().len() == elsifs.drop_first().len());
        assert forall|k: int| 0 <= k < elsifs.drop_first().len()
            implies v.drop_first()[k]@ == spec_elsif_body(elsifs.drop_first()[k]) by {
            assert(v.drop_first()[k] == v[k + 1]);
            assert(elsifs.drop_first()[k] == elsifs[k + 1]);
        };
        lemma_elsif_bodies_prefix(elsifs.drop_first(), v.drop_first());
        reveal_with_fuel(spec_elsif_bodies, 2);
        assert(spec_elsif_bodies(elsifs) == seq![b0@].add(spec_elsif_bodies(elsifs.drop_first())));
        assert(v[0]@ == spec_elsif_bodies(elsifs)[0]);
        assert forall|k: int| 1 <= k < v.len()
            implies v[k]@ == spec_elsif_bodies(elsifs)[k] by {
            assert(v[k] == v.drop_first()[k - 1]);
            assert(spec_elsif_bodies(elsifs)[k] == spec_elsif_bodies(elsifs.drop_first())[k - 1]);
        };
    }
}

proof fn lemma_case_bodies_prefix(clauses: Seq<ir::IrCaseClause>, v: Seq<&Vec<ir::IrStmt>>)
    requires
        v.len() == clauses.len(),
        forall|k: int| 0 <= k < clauses.len() ==> v[k]@ == spec_case_body(clauses[k]),
    ensures
        spec_case_bodies(clauses).len() == v.len(),
        forall|k: int| 0 <= k < v.len() ==> v[k]@ == spec_case_bodies(clauses)[k],
    decreases clauses.len(),
{
    if clauses.len() == 0 {
        reveal_with_fuel(spec_case_bodies, 2);
    } else {
        assert(v[0]@ == clauses[0].body@);
        assert(v.drop_first().len() == clauses.drop_first().len());
        assert forall|k: int| 0 <= k < clauses.drop_first().len()
            implies v.drop_first()[k]@ == spec_case_body(clauses.drop_first()[k]) by {
            assert(v.drop_first()[k] == v[k + 1]);
            assert(clauses.drop_first()[k] == clauses[k + 1]);
        };
        lemma_case_bodies_prefix(clauses.drop_first(), v.drop_first());
        reveal_with_fuel(spec_case_bodies, 2);
        assert(spec_case_bodies(clauses) == seq![clauses[0].body@].add(spec_case_bodies(clauses.drop_first())));
        assert(v[0]@ == spec_case_bodies(clauses)[0]);
        assert forall|k: int| 1 <= k < v.len()
            implies v[k]@ == spec_case_bodies(clauses)[k] by {
            assert(v[k] == v.drop_first()[k - 1]);
            assert(spec_case_bodies(clauses)[k] == spec_case_bodies(clauses.drop_first())[k - 1]);
        };
    }
}

proof fn lemma_except_bodies_prefix(excepts: Seq<ir::TryExcept>, v: Seq<&Vec<ir::IrStmt>>)
    requires
        v.len() == excepts.len(),
        forall|k: int| 0 <= k < excepts.len() ==> v[k]@ == spec_except_body(excepts[k]),
    ensures
        spec_except_bodies(excepts).len() == v.len(),
        forall|k: int| 0 <= k < v.len() ==> v[k]@ == spec_except_bodies(excepts)[k],
    decreases excepts.len(),
{
    if excepts.len() == 0 {
        reveal_with_fuel(spec_except_bodies, 2);
    } else {
        assert(v[0]@ == excepts[0].body@);
        assert(v.drop_first().len() == excepts.drop_first().len());
        assert forall|k: int| 0 <= k < excepts.drop_first().len()
            implies v.drop_first()[k]@ == spec_except_body(excepts.drop_first()[k]) by {
            assert(v.drop_first()[k] == v[k + 1]);
            assert(excepts.drop_first()[k] == excepts[k + 1]);
        };
        lemma_except_bodies_prefix(excepts.drop_first(), v.drop_first());
        reveal_with_fuel(spec_except_bodies, 2);
        assert(spec_except_bodies(excepts) == seq![excepts[0].body@].add(spec_except_bodies(excepts.drop_first())));
        assert(v[0]@ == spec_except_bodies(excepts)[0]);
        assert forall|k: int| 1 <= k < v.len()
            implies v[k]@ == spec_except_bodies(excepts)[k] by {
            assert(v[k] == v.drop_first()[k - 1]);
            assert(spec_except_bodies(excepts)[k] == spec_except_bodies(excepts.drop_first())[k - 1]);
        };
    }
}

proof fn lemma_views_push(v: Seq<String>, w: String)
    ensures spec_views(v.push(w)) == spec_views(v).push(w@),
    decreases v.len(),
{
    if v.len() == 0 {
        assert(v.push(w).len() == 1);
        assert(v.push(w)[0] == w);
        assert(v.push(w).drop_first() == Seq::<String>::empty());
        reveal_with_fuel(spec_views, 2);
    } else {
        assert(v.push(w).len() > 0);
        assert(v.push(w)[0] == v[0]);
        assert(v.push(w).drop_first() == v.drop_first().push(w)) by {
            assert(v.push(w).drop_first().len() == v.drop_first().push(w).len());
            assert forall|j: int| 0 <= j < v.push(w).drop_first().len()
                implies v.push(w).drop_first()[j] == v.drop_first().push(w)[j] by {
            };
        };
        lemma_views_push(v.drop_first(), w);
        reveal_with_fuel(spec_views, 2);
    }
}

} // verus!

#[path = "../../src/transforms/dead_fn_elim.rs"]
mod real;

fn main() {}
