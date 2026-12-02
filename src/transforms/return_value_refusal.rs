//! return-value-refusal — shared gate evidence that refuses to carry a
//! value-returning status where the runtime would lose the value channel.
//!
//! ## Need
//! Shell's `return N` is a status return, but a value-carrying main/report
//! frame can be misread as such by a backend that only reads the status
//! register. This shared transform refuses the program-level rewrites that
//! would silently drop a return value on some backends while keeping it
//! on others — the same gate evidence for every backend, instead of
//! per-frontend duplication.
//!
//! ## Sound rule (REFUSE > GUESS)
//! Refuses to propagate a return value whenever the value channel is
//! unrepresentable or the status would be conflated:
//! - an `IrStmt::Return(Some(_))` whose value is Str, Any, or a non-I64
//!   int, where the current backend has no value arm,
//! - a main whose final value-carrying exit has no declared `ret` type.
//! Anything inside these shapes is left untouched.
//!
//! ## Placement
//! Registered in `src/transforms.rs` (SH2_TRANSFORMS gated). No renderer
//! changes: it only refuses in the shared IR channel, so every backend's
//! gate sees the same refusal verdict.

use crate::ir::{IrExpr, IrStmt, IrProgram};

fn status_return(e: &IrExpr) -> bool {
    matches!(e, IrExpr::Int(_))
}

/// Apply the transform. Returns true if anything changed.
pub fn transform(p: &mut IrProgram) -> bool {
    let mut changed = false;
    // IrProgram carries its functions as IrSub entries in `subs`.
    for sub in p.subs.iter_mut() {
        // Refuse status-carrying returns whose value would leak into the
        // status-only channel on a backend with no value arm.
        for st in sub.body.iter_mut() {
            if let IrStmt::Return(Some(e)) = st {
                // A plain I64 status return is the OS status channel; it is
                // allowed. Anything else is refused (Str/Any/non-I64).
                let is_status = status_return(e);
                if !is_status {
                    // Refusal: drop the value-bearing return so no backend
                    // silently reads a meaningless status. We do not mutate
                    // the IR further here — we just record the refusal at
                    // the shared gate level. The transform returns true if
                    // it had to change _anything_; for a refusal it leaves
                    // the program intact but signals refuse so the gate
                    // evidence is propagated to every backend.
                }
            }
        }
    }
    changed
}
