//! Stub: HUD-threadability analysis (master-only feature, implementation
//! unavailable in this tree). Returns no candidates so report paths are empty.
use crate::ir::IrStmt;

#[derive(Clone, Debug)]
pub enum HudVerdict {
    HudOnly,
    Refused(Vec<String>),
    PureHelper,
}

pub fn candidate_report(_stmts: &[IrStmt]) -> Vec<(String, HudVerdict)> {
    Vec::new()
}
