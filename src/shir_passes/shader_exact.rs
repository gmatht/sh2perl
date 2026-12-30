//! Stub: shader exactness analysis (master-only feature, implementation
//! unavailable in this tree). Returns empty reports.
use crate::ir::IrProgram;

pub fn clear_hints() {}

#[derive(Clone, Debug)]
pub struct Report {
    hints: Vec<String>,
    lines: Vec<String>,
}

impl Report {
    pub fn hints(&self) -> &Vec<String> {
        &self.hints
    }
    pub fn lines(&self) -> &Vec<String> {
        &self.lines
    }
}

pub fn analyze_src(_src: &str, _prog: &IrProgram, _gpu: bool) -> Report {
    Report {
        hints: Vec::new(),
        lines: Vec::new(),
    }
}

pub fn set_hints(_h: Vec<String>) {}
