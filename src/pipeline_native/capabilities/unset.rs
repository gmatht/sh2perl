//! Capability: `unset VAR…` → native undef.
//!
//! Type-agnostic: bash `unset x` removes the variable whatever its kind, so
//! the emission clears all three perl sigils by symbol-table name inside a
//! `no strict 'refs'` block (undef-ing a slot that doesn't exist is a
//! harmless no-op). This makes `${x+x}`-style "is-set" reads see "unset"
//! regardless of whether the variable was scalar/array/hash.
//!
//! The ENVIRONMENT is a separate store here, and `unset` must clear it too:
//! an `export NAME=…` writes `$ENV{NAME}` (not `${NAME}`), so a bare
//! `undef ${'NAME'}` left the export visible to both `${NAME:-…}` reads and
//! every child process. bash removes an exported variable from the
//! environment on `unset`, so the emission adds `delete $ENV{NAME}`
//! (064_20_nested_subshells_environment_variables: `export DEBUG=1` …
//! `unset DEBUG` … `echo ${DEBUG:-unset}` printed `1`).

use crate::ir::IrExpr;
use crate::pipeline_native::{NativeCtx, NativeEmit};

pub(crate) fn emit(ctx: &NativeCtx) -> Option<NativeEmit> {
    let NativeCtx::Exec { call, cond: false } = ctx else {
        return None;
    };
    let IrExpr::Call { func, args } = call else {
        return None;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return None;
    }
    if !matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "unset") {
        return None;
    }
    let words: Vec<&IrExpr> = crate::ir::exec_word_args(args);
    if words.is_empty() {
        return None;
    }
    let mut out = String::new();
    for w in &words {
        let name = crate::ir::grep_lit_str(w)?;
        // A flag word (`unset -v x` / `unset -f f`) is not a variable name;
        // the shape is not expressible here, so let the caller fall back
        // rather than emit `undef ${'-v'}`.
        if name.starts_with('-') {
            return None;
        }
        // The VALUE lives in the perl sigil that matches its kind, so the
        // undef must be DIRECT: `undef ${'name'}` is a symbolic reference to
        // the PACKAGE slot and cannot clear the `my $name` this renderer
        // declares — `x=temp; unset x; echo ${x-D}` printed `temp`, and the
        // name went on being exported to children as set.
        if crate::ir::array_var_pub(&name) {
            out.push_str(&format!(" undef @{n}; delete $ENV{{{n}}};", n = name));
        } else if crate::ir::hash_var_pub(&name) {
            out.push_str(&format!(" undef %{n}; delete $ENV{{{n}}};", n = name));
        } else {
            out.push_str(&format!(" undef ${n}; delete $ENV{{{n}}};", n = name));
        }
    }
    out.push_str("\n$main_exit_code = $CHILD_ERROR = 0;");
    Some(NativeEmit::Stmt(out))
}
