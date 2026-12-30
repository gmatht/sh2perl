//! shader-exact — source pragmas declaring the EXACTNESS CONTRACT of a
//! GPU-lowered region, plus the verdict a renderer reads.
//!
//! ## Why
//! CPU (fixed-point / i64) execution is the exact reference. A GPU
//! lowering (`SH2_FB_GPU=1`, `SH2_FB_GPU_HUD=1`, `SH2_FB_WSI=1`) computes
//! in float32 and rasterizes differently, so it is APPROXIMATE by nature.
//! Most shader math may safely be approximate; some is parity-sensitive
//! (integer div/mod, counters, overflow-prone accumulators, anything whose
//! result feeds a zero-tolerance parity gate). This pass gives the author
//! two pragmas in the `.sh` itself (the file keeps running as a true
//! transpile — pragmas are comments):
//!
//! ```text
//! #@shader exact
//! #@shader approx=f32|f64|i32
//! #@shader approx=fixed:Qm.n          (e.g. fixed:16.16)
//! #@shader fallback=cpu
//! #@shader default exact|approx=...   file-level default (rest of file)
//! ```
//!
//! ## Scope — lexical, block-inherited
//! A pragma applies to the NEXT SYNTACTIC BLOCK: a function body (the
//! normal unit), or an explicit `{ … }` / shader block. Inside that block
//! the mode and precision INHERIT into nested blocks, and a nearer pragma
//! overrides them for its own block subtree. Unmarked code inherits the
//! nearest enclosing mark; with no enclosing mark the default policy
//! (below) decides.
//!
//! A pragma immediately before a plain STATEMENT (no block) is a legal
//! per-statement escape hatch. It tightens the enclosing region (an exact
//! statement inside an approx function makes the function's requirement
//! exact) — safe because exact is the stronger requirement.
//!
//! This is NOT "until the next pragma line": a mark ends with its block.
//! Only `#@shader default …` is file-scoped, and only at file scope.
//!
//! `#@shader fallback=cpu` is a separate directive that merges onto the
//! same block (so `#@shader exact` + `#@shader fallback=cpu` before one
//! function is legal). It means: if the requested precision is not
//! available on the device, evaluate the region on the CPU reference
//! instead of refusing. It inherits like the mode and can only be turned
//! on (there is no `fallback=none`).
//!
//! ## Default policy
//! * CPU path: everything is exact by definition (no lowering, no change).
//! * GPU mode (`SH2_FB_GPU=1`): a GPU-lowered DRAW function (one that calls
//!   `fb_blocks`/`fb_overlay`/`fb_tris`/…) defaults to APPROXIMATE (`f32`)
//!   — the raster/shade is what the GPU changes. Any other shader-shaped
//!   region defaults to EXACT when its computation is parity-sensitive and
//!   integer-valued (div/mod, bit ops, `**`, i64-magnitude literals,
//!   width-unknown integer arithmetic), APPROX (`f32`) otherwise.
//!   Float-provenance regions (values that enter through a float varying/
//!   attribute) are approximate by default: they are already float, so
//!   "exact" is not a reachable claim inside the shader.
//! * `#@shader default exact` at the top of the file makes every GPU-lowered
//!   region exact unless a nearer pragma overrides it — correctness-first.
//!
//! ## Precision semantics (implemented subset + TODO)
//!
//! | requested | satisfied by | on a device without the capability |
//! |---|---|---|
//! | `exact`, i32-range ints | integer GLSL (`int`, i32) | — (always available) |
//! | `exact`, wider than i32 / unknown width | `shaderInt64` → int64 GLSL (emitter TODO) | `fallback=cpu` → CPU, else refused |
//! | `exact`, float-provenance value | never exact inside a shader | `fallback=cpu` → CPU, else refused |
//! | `exact`, `bc`/arbitrary precision | never exact on GPU float/int | `fallback=cpu` → CPU, else refused |
//! | `approx=f32` (also bare `approx`) | f32 GLSL, always | — |
//! | `approx=f64` | `shaderFloat64` | `fallback=cpu` → CPU, else refused |
//! | `approx=i32` | 32-bit ints + range diagnostic | — |
//! | `approx=fixed:Qm.n` | fixed-point GLSL, `Q+n <= 32` | — |
//!
//! A width/range downgrade that the author explicitly asked for is a
//! diagnostic, never silent: `SHADER_NOTE …,` e.g. `exact i64 -> split-i32`
//! (documented TODO policy) or `approx=i32: 2 literals exceed i32`. A
//! capability-driven fallback is `SHADER_FALLBACK … reason=…`.
//!
//! ## Refuse > guess
//! An exact requirement is satisfiable here only by **integer GLSL** (the
//! chosen minimal-safe lowering; CPU-uniform hoisting is the documented
//! alternative, not emitted by this renderer). If it cannot be satisfied
//! and `fallback=cpu` was not requested, the region is REFUSED and the GPU
//! lift skips it. An approximate region is representable subject to its
//! precision's capability; the report lists the divergence classes.
//!
//! ## Device capabilities
//! `SH2_SHADER_CAPS=int64,float64` (or `SH2_SHADER_INT64=1` /
//! `SH2_SHADER_FLOAT64=1`) is how the driver exports what the device
//! actually advertises (Vulkan `shaderInt64` / `shaderFloat64`, GLSL
//! `GL_EXT_shader_explicit_arithmetic_types_*`). Unset = unavailable, so
//! the default is the conservative ES 3.00 answer: no 64-bit anything.
//!
//! ## Placement
//! Analysis-only, like `gpu_lift` / `hud_threadable`: it mutates nothing.
//! `otranspilerl --shader-report` prints the report; a GLSL render consults
//! [`region_hint`] (only under GPU mode) to annotate the emitted shader.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{ArithAst, IrExpr, IrProgram, IrStmt};
use crate::shir_passes::gpu_lift::{
    DRAW_CALLS, FRAGMENT_BRIDGES, VERTEX_BRIDGES, VERTEX_OUTPUTS,
};

pub const PRAGMA_PREFIX: &str = "#@shader";

/// i32 bound — GLSL ES 3.00 `int` is 32-bit and bash arithmetic is i64.
const I32_MAX: i128 = i32::MAX as i128;
const I32_MIN: i128 = i32::MIN as i128;

/// Exactness mode. `Exact` is the STRICTER requirement (`Exact > Approx`
/// under `Ord`), which is what the join over a region subtree uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Approx,
    Exact,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Exact => "exact",
            Mode::Approx => "approx",
        }
    }
}

/// The precision qualifier of an `approx` region (`exact` implies integer
/// arithmetic and takes no qualifier).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    /// binary32 — 24-bit mantissa. The ES 3.00 default.
    F32,
    /// binary64 — 53-bit mantissa. Needs `shaderFloat64`.
    F64,
    /// 32-bit two's-complement integers with truncating div/mod.
    I32,
    /// Signed fixed-point Q`int_bits`.`frac_bits`.
    Fixed { int_bits: u32, frac_bits: u32 },
}

impl Precision {
    pub fn as_str(self) -> String {
        match self {
            Precision::F32 => "f32".into(),
            Precision::F64 => "f64".into(),
            Precision::I32 => "i32".into(),
            Precision::Fixed { int_bits, frac_bits } => {
                format!("fixed:{int_bits}.{frac_bits}")
            }
        }
    }

    /// Total bit width of a fixed-point format (0 for the float/int forms).
    pub fn fixed_width(self) -> Option<u32> {
        match self {
            Precision::Fixed { int_bits, frac_bits } => Some(int_bits + frac_bits),
            _ => None,
        }
    }
}

/// The chosen semantics for an accepted EXACT region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExactSemantics {
    /// Emitted as integer GLSL (`int`, 32-bit) — the value path stays
    /// integer and division/modulo therefore match bash for i32-range
    /// operands. Width safety was proven by the interval analysis.
    IntegerGlsl32,
    /// 64-bit integer GLSL (`GL_EXT_shader_explicit_arithmetic_types_int64`
    /// / Vulkan `shaderInt64`). The emitter does not yet spell the 64-bit
    /// types (TODO); the verdict records the required capability.
    IntegerGlsl64,
}

impl ExactSemantics {
    pub fn as_str(self) -> &'static str {
        match self {
            ExactSemantics::IntegerGlsl32 => "integer-glsl-i32",
            ExactSemantics::IntegerGlsl64 => "integer-glsl-i64",
        }
    }
}

/// The verdict for one region under the active mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// CPU mode: the reference path executes the region — exact by
    /// definition, nothing is lowered.
    CpuExact,
    /// Not GPU-lowered (a host function): CPU execution is the reference.
    NotLowered,
    /// Accepted exact region (lowered with `semantics`).
    Exact(ExactSemantics),
    /// Accepted approximate region at `precision`; the listed classes may
    /// diverge.
    Approx { precision: Precision, classes: Vec<&'static str> },
    /// The requested precision is unavailable and `fallback=cpu` asked for
    /// the CPU reference instead (the reason names what was missing).
    FallbackCpu(String),
    /// Refused: a requirement this renderer cannot satisfy, or a
    /// malformed/unbound pragma. The region is not GPU-lowered.
    Refused(String),
}

impl Verdict {
    pub fn as_str(&self) -> String {
        match self {
            Verdict::CpuExact => "cpu-exact".into(),
            Verdict::NotLowered => "not-lowered".into(),
            Verdict::Exact(s) => format!("exact({})", s.as_str()),
            Verdict::Approx { precision, classes } => {
                format!("approx={}({})", precision.as_str(), classes.join(","))
            }
            Verdict::FallbackCpu(r) => format!("fallback-cpu({r})"),
            Verdict::Refused(r) => format!("refused({r})"),
        }
    }

    pub fn is_refused(&self) -> bool {
        matches!(self, Verdict::Refused(_))
    }

    pub fn is_fallback(&self) -> bool {
        matches!(self, Verdict::FallbackCpu(_))
    }
}

/// What kind of region the source scanner found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    /// File-level region (holds the `#@shader default` decision).
    File,
    /// A bash function body (the normal unit).
    Function(String),
    /// An explicit `{ … }` / shader block inside a function.
    Block,
    /// A per-statement escape hatch.
    Statement,
}

impl ScopeKind {
    pub fn as_str(&self) -> String {
        match self {
            ScopeKind::File => "file".into(),
            ScopeKind::Function(n) => format!("fn:{n}"),
            ScopeKind::Block => "block".into(),
            ScopeKind::Statement => "stmt".into(),
        }
    }
}

/// Where the effective mode came from. Rendered verbatim in the report so
/// an author can see the inheritance chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    OwnPragma(usize),
    Inherited { from: String, line: usize },
    FileDefault(usize),
    PolicyDefault(&'static str),
}

impl Origin {
    pub fn as_str(&self) -> String {
        match self {
            Origin::OwnPragma(l) => format!("own:#@shader@line {l}"),
            Origin::Inherited { from, line } => format!("inherited:{from}@line {line}"),
            Origin::FileDefault(l) => format!("file-default@line {l}"),
            Origin::PolicyDefault(why) => format!("policy:{why}"),
        }
    }
}

/// One reported region.
#[derive(Clone, Debug)]
pub struct Region {
    pub kind: ScopeKind,
    /// First source line the region covers (1-based; `0` = whole file).
    pub line: usize,
    /// Last source line, for blocks/statements.
    pub end_line: usize,
    /// Effective mode (after inheritance); `None` = default policy decides.
    pub mode: Option<Mode>,
    /// Effective precision (after inheritance); `None` when exact/unmarked.
    pub precision: Option<Precision>,
    pub origin: Origin,
    /// True when a descendant pragma raised the requirement to exact.
    pub raised_by: Option<usize>,
    /// True when this region (or an enclosing one) asked for `fallback=cpu`.
    pub fallback_cpu: bool,
    pub verdict: Verdict,
    /// Downgrade / range diagnostics (never silent).
    pub notes: Vec<String>,
}

/// The file-level `#@shader default …` decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileDefault {
    pub mode: Mode,
    pub precision: Option<Precision>,
    /// False for a bare `approx` (precision taken as the documented f32).
    pub precision_explicit: bool,
    pub line: usize,
}

/// A malformed / unbindable pragma, reported but never acted on.
#[derive(Clone, Debug)]
pub struct PragmaError {
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    /// True when GPU lowering is active (`SH2_FB_GPU=1` or similar).
    pub gpu_mode: bool,
    pub caps: Caps,
    pub file_default: Option<FileDefault>,
    pub regions: Vec<Region>,
    pub errors: Vec<PragmaError>,
    /// Per-function hint for the GLSL renderer (accepted regions only).
    pub fn_hints: BTreeMap<String, (Mode, Verdict)>,
}

impl Report {
    /// Accepted function-level hints, as the GLSL renderer wants them.
    pub fn hints(&self) -> &BTreeMap<String, (Mode, Verdict)> {
        &self.fn_hints
    }

    pub fn count(&self, pred: impl Fn(&Verdict) -> bool) -> usize {
        self.regions.iter().filter(|r| pred(&r.verdict)).count()
    }

    /// The diagnostic text (`otranspilerl --shader-report`). Stable line
    /// shapes: one `SHADER_*` line per fact, so a script can grep it.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.push(format!(
            "# shader-exact report — mode: {}",
            if self.gpu_mode {
                "gpu (SH2_FB_GPU is set: GPU lowering active)"
            } else {
                "cpu (no GPU lowering; the CPU fixed-point path is the exact reference)"
            }
        ));
        out.push("SHADER_POLICY cpu=exact gpu=approximate parity_gate_tolerance=0".to_string());
        out.push(format!(
            "SHADER_CAPS shaderInt64={} shaderFloat64={}",
            self.caps.shader_int64, self.caps.shader_float64
        ));
        if let Some(d) = self.file_default {
            let mut l = format!(
                "SHADER_DEFAULT mode={} precision={} line={}",
                d.mode.as_str(),
                d.precision.map(|p| p.as_str()).unwrap_or_else(|| "-".into()),
                d.line
            );
            if !d.precision_explicit && d.mode == Mode::Approx {
                l.push_str(" (unqualified: f32)");
            }
            out.push(l);
        }
        for e in &self.errors {
            out.push(format!("SHADER_ERROR line={} {}", e.line, e.message));
        }
        for r in &self.regions {
            let mode = r.mode.map(|m| m.as_str()).unwrap_or("default");
            let precision = r
                .precision
                .map(|p| p.as_str())
                .unwrap_or_else(|| "-".into());
            let scope = r.kind.as_str();
            let mut line = format!("SHADER_REGION {scope} line={}", r.line);
            if r.end_line > r.line {
                line.push_str(&format!("..{}", r.end_line));
            }
            line.push_str(&format!(
                " mode={mode} precision={precision} origin={} verdict={}",
                r.origin.as_str(),
                r.verdict.as_str()
            ));
            if r.fallback_cpu {
                line.push_str(" fallback=cpu");
            }
            if let Some(l) = r.raised_by {
                line.push_str(&format!(" raised-by-exact@line {l}"));
            }
            let tag = match &r.verdict {
                Verdict::Refused(_) => "SHADER_REFUSED",
                Verdict::FallbackCpu(_) => "SHADER_FALLBACK",
                Verdict::Approx { .. } => "SHADER_APPROX",
                Verdict::Exact(_) => "SHADER_EXACT",
                _ => "SHADER_REGION",
            };
            out.push(line.replacen("SHADER_REGION", tag, 1));
            for n in &r.notes {
                out.push(format!("SHADER_NOTE {scope} line={} {n}", r.line));
            }
        }
        let exact = self.count(|v| matches!(v, Verdict::Exact(_)));
        let approx = self.count(|v| matches!(v, Verdict::Approx { .. }));
        let refused = self.count(Verdict::is_refused);
        let fallback = self.count(Verdict::is_fallback);
        let cpu = self.count(|v| matches!(v, Verdict::CpuExact | Verdict::NotLowered));
        out.push(format!(
            "SHADER_EXACT={exact} SHADER_APPROX={approx} SHADER_REFUSED={refused} \
             SHADER_FALLBACK={fallback} SHADER_CPU={cpu}"
        ));
        if !self.gpu_mode {
            out.push(
                "SHADER_HINT re-run with SH2_FB_GPU=1 to see the GPU-mode verdicts".to_string(),
            );
        }
        out
    }
}

// ── device capabilities ────────────────────────────────────────────

/// What the target device advertises. The driver exports this (Vulkan
/// `shaderInt64` / `shaderFloat64`, GLSL
/// `GL_EXT_shader_explicit_arithmetic_types_*`); absent = unavailable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub shader_int64: bool,
    pub shader_float64: bool,
}

impl Caps {
    pub fn from_env() -> Self {
        let listed = std::env::var("SH2_SHADER_CAPS").unwrap_or_default();
        let has = |n: &str| listed.split(',').any(|t| t.trim().eq_ignore_ascii_case(n));
        let flag = |n: &str| std::env::var(n).map(|v| v == "1").unwrap_or(false);
        Caps {
            shader_int64: has("int64") || has("shaderint64") || flag("SH2_SHADER_INT64"),
            shader_float64: has("float64") || has("shaderfloat64") || flag("SH2_SHADER_FLOAT64"),
        }
    }
}

// ── thread-local hint channel (read by the GLSL renderer) ──────────

thread_local! {
    static HINTS: RefCell<BTreeMap<String, (Mode, Verdict)>> = const { RefCell::new(BTreeMap::new()) };
}

/// Install the accepted region hints for the current render. Called by the
/// driver only when GPU lowering is requested; an empty map leaves the
/// emitted shader byte-identical to the unmarked one.
pub fn set_hints(hints: BTreeMap<String, (Mode, Verdict)>) {
    HINTS.with(|h| *h.borrow_mut() = hints);
}

pub fn clear_hints() {
    HINTS.with(|h| h.borrow_mut().clear());
}

/// The hint for a function, if the driver installed one.
pub fn region_hint(name: &str) -> Option<(Mode, Verdict)> {
    HINTS.with(|h| h.borrow().get(name).cloned())
}

// ── source scan: pragmas, blocks, function headers ─────────────────

#[derive(Clone, Debug)]
enum Directive {
    /// `exact` or `approx[=precision]`
    Mode {
        mode: Mode,
        precision: Option<Precision>,
        precision_explicit: bool,
    },
    /// `fallback=cpu`
    FallbackCpu,
}

#[derive(Clone, Debug)]
struct Pragma {
    line: usize,
    dir: Option<Directive>,
    default: bool,
}

#[derive(Clone, Debug, Default)]
struct Mark {
    mode: Option<Mode>,
    precision: Option<Precision>,
    precision_explicit: bool,
    mode_line: Option<usize>,
    fallback_cpu: bool,
    fallback_line: Option<usize>,
}

impl Mark {
    fn is_empty(&self) -> bool {
        self.mode.is_none() && !self.fallback_cpu
    }
}

#[derive(Clone, Debug)]
struct Block {
    start_line: usize,
    end_line: usize,
    start_off: usize,
    parent: Option<usize>,
    name: Option<String>,
    /// Mode / precision / fallback declared directly on this block.
    mark: Mark,
    /// Statement escape hatches inside this block (line, mode).
    stmt_marks: Vec<(usize, Mode)>,
    children: Vec<usize>,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

/// Line number (1-based) of a byte offset.
fn line_at(src: &[u8], off: usize) -> usize {
    1 + src[..off.min(src.len())].iter().filter(|&&c| c == b'\n').count()
}

/// Blank everything that is not code: single/double-quoted strings,
/// `${…}` parameter expansions, comments, and heredoc bodies. Newlines are
/// preserved so byte offsets and line numbers stay aligned with the source.
///
/// This is a lexical scan, not a parser: it is deliberately narrow so that
/// brace matching cannot be fooled by the constructs that matter (quotes,
/// `${var}`, comments, heredocs). Any brace it sees is a real block brace.
fn sanitize(src: &[u8]) -> (Vec<u8>, Vec<PragmaError>) {
    let mut mask = src.to_vec();
    let mut errors = Vec::new();
    let mut i = 0usize;
    let n = src.len();
    let mut quote: Option<u8> = None;
    // Depth of `$(( … ))` arithmetic. A `<<` inside arithmetic is a SHIFT,
    // not a heredoc; without this the scanner eats the rest of the file
    // looking for a `bg_k` delimiter (found on MIMEcroft's GMASK loop).
    let mut arith_depth: u32 = 0;
    while i < n {
        let c = src[i];
        if let Some(q) = quote {
            if c == b'\n' {
                // A quote cannot span a logical line in the corpus; end the
                // string state so one malformed quote does not blank the file.
                quote = None;
                i += 1;
                continue;
            }
            if c == b'\\' && q == b'"' {
                mask[i] = b' ';
                if i + 1 < n {
                    mask[i + 1] = b' ';
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if c == q {
                quote = None;
                mask[i] = b' ';
                i += 1;
                continue;
            }
            if q == b'"' && c == b'$' && i + 1 < n && src[i + 1] == b'{' {
                let mut depth = 0i32;
                while i < n {
                    match src[i] {
                        b'{' => {
                            depth += 1;
                            mask[i] = b' ';
                        }
                        b'}' => {
                            depth -= 1;
                            mask[i] = b' ';
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        b'\n' => {}
                        _ => mask[i] = b' ',
                    }
                    i += 1;
                }
                continue;
            }
            if c != b'\n' {
                mask[i] = b' ';
            }
            i += 1;
            continue;
        }
        match c {
            b'$' if i + 2 < n && src[i + 1] == b'(' && src[i + 2] == b'(' => {
                // `$(( … ))` — code, not strings: `<<` is a shift and `{}`
                // (outside `${}`) is not a block brace.
                arith_depth += 1;
                i += 3;
            }
            b')' if arith_depth > 0 && i + 1 < n && src[i + 1] == b')' => {
                arith_depth = arith_depth.saturating_sub(1);
                i += 2;
            }
            b'$' if i + 1 < n && src[i + 1] == b'{' => {
                // Unquoted `${…}` is a parameter expansion, not a block.
                let mut depth = 0i32;
                let mut j = i;
                while j < n {
                    match src[j] {
                        b'{' => {
                            depth += 1;
                            mask[j] = b' ';
                        }
                        b'}' => {
                            depth -= 1;
                            mask[j] = b' ';
                            if depth == 0 {
                                j += 1;
                                break;
                            }
                        }
                        b'\n' => break,
                        _ => mask[j] = b' ',
                    }
                    j += 1;
                }
                i = j;
            }
            b'\\' => {
                if i + 1 < n {
                    mask[i] = b' ';
                    mask[i + 1] = b' ';
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                quote = Some(c);
                mask[i] = b' ';
                i += 1;
            }
            b'#' => {
                let prev = if i == 0 { b'\n' } else { src[i - 1] };
                let starts_comment = matches!(
                    prev,
                    b'\n' | b' ' | b'\t' | b'\r' | b';' | b'|' | b'&' | b'('
                );
                if starts_comment {
                    while i < n && src[i] != b'\n' {
                        mask[i] = b' ';
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            b'<' if arith_depth == 0 && i + 1 < n && src[i + 1] == b'<' => {
                let start = i;
                let mut j = i + 2;
                let strip_tabs = j < n && src[j] == b'-';
                if strip_tabs {
                    j += 1;
                }
                while j < n && (src[j] == b' ' || src[j] == b'\t') {
                    j += 1;
                }
                let qch = if j < n && (src[j] == b'\'' || src[j] == b'"') {
                    let q = src[j];
                    j += 1;
                    Some(q)
                } else {
                    None
                };
                let d0 = j;
                while j < n && is_ident(src[j]) {
                    j += 1;
                }
                if j > d0 {
                    let delim = src[d0..j].to_vec();
                    if qch.is_some() && j < n {
                        j += 1; // closing quote
                    }
                    for m in start..j.min(n) {
                        mask[m] = b' ';
                    }
                    let mut k = j;
                    while k < n && src[k] != b'\n' {
                        k += 1;
                    }
                    let mut p = (k + 1).min(n);
                    loop {
                        let line_end = src[p..]
                            .iter()
                            .position(|&c| c == b'\n')
                            .map(|x| p + x)
                            .unwrap_or(n);
                        let mut ls = p;
                        if strip_tabs {
                            while ls < line_end && src[ls] == b'\t' {
                                ls += 1;
                            }
                        }
                        let hit = &src[ls..line_end] == delim.as_slice();
                        for m in p..line_end {
                            mask[m] = b' ';
                        }
                        p = (line_end + 1).min(n);
                        if hit || p >= n {
                            break;
                        }
                    }
                    i = p;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    if quote.is_some() {
        errors.push(PragmaError {
            line: line_at(src, n),
            message: "unterminated string while scanning block structure".into(),
        });
    }
    (mask, errors)
}

/// Parse a precision token (`f32`, `f64`, `i32`, `fixed:Qm.n`).
fn parse_precision(s: &str) -> Result<Precision, String> {
    match s {
        "f32" => Ok(Precision::F32),
        "f64" => Ok(Precision::F64),
        "i32" => Ok(Precision::I32),
        _ => {
            let Some(rest) = s.strip_prefix("fixed:") else {
                return Err(format!(
                    "unknown precision {s:?} (expected f32, f64, i32, or fixed:Qm.n)"
                ));
            };
            let Some((q, n)) = rest.split_once('.') else {
                return Err(format!(
                    "fixed-point needs Q.n (e.g. fixed:16.16), got {rest:?}"
                ));
            };
            let int_bits: u32 = q
                .parse()
                .map_err(|_| format!("fixed-point integer bits {q:?} is not a number"))?;
            let frac_bits: u32 = n
                .parse()
                .map_err(|_| format!("fixed-point fraction bits {n:?} is not a number"))?;
            let total = int_bits + frac_bits;
            if total == 0 || total > 32 {
                return Err(format!(
                    "fixed:{int_bits}.{frac_bits} covers {total} bits; this target supports 1..=32"
                ));
            }
            Ok(Precision::Fixed { int_bits, frac_bits })
        }
    }
}

/// Parse `#@shader …` directives from raw source lines.
fn parse_pragmas(src: &str) -> (Vec<Pragma>, Vec<PragmaError>) {
    let mut pragmas = Vec::new();
    let mut errors = Vec::new();
    for (idx, raw) in src.lines().enumerate() {
        let line = idx + 1;
        let t = raw.trim();
        if !t.starts_with(PRAGMA_PREFIX) {
            continue;
        }
        let body = t[PRAGMA_PREFIX.len()..].trim();
        let mut toks: Vec<&str> = body.split_whitespace().collect();
        let default = toks.first() == Some(&"default");
        if default {
            toks.remove(0);
        }
        if toks.is_empty() {
            errors.push(PragmaError {
                line,
                message: format!(
                    "empty pragma (expected exact, approx[=precision], fallback=cpu{})",
                    if default { ", or a default form" } else { "" }
                ),
            });
            continue;
        }
        if toks.len() > 1 {
            errors.push(PragmaError {
                line,
                message: "expected one directive per pragma line (combine with a second `#@shader` line)"
                    .into(),
            });
            continue;
        }
        let tok = toks[0];
        let (key, val) = match tok.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.trim())),
            None => (tok, None),
        };
        let dir = match (key, val) {
            ("exact", None) => Ok(Directive::Mode {
                mode: Mode::Exact,
                precision: None,
                precision_explicit: false,
            }),
            ("exact", Some(v)) => Err(format!("`exact` takes no qualifier (got {v:?})")),
            ("approx", None) => Ok(Directive::Mode {
                mode: Mode::Approx,
                precision: Some(Precision::F32),
                precision_explicit: false,
            }),
            ("approx", Some(v)) => match parse_precision(v) {
                Ok(p) => Ok(Directive::Mode {
                    mode: Mode::Approx,
                    precision: Some(p),
                    precision_explicit: true,
                }),
                Err(e) => Err(e),
            },
            ("fallback", Some("cpu")) if !default => Ok(Directive::FallbackCpu),
            ("fallback", Some(v)) => {
                Err(format!("only `fallback=cpu` is supported (got fallback={v})"))
            }
            ("fallback", None) => Err("`fallback` needs a target (`fallback=cpu`)".into()),
            (other, _) => Err(format!(
                "unknown pragma {other:?} (expected exact, approx[=precision], fallback=cpu{})",
                if default { ", or default …" } else { "" }
            )),
        };
        match dir {
            Ok(dir) => pragmas.push(Pragma { line, dir: Some(dir), default }),
            Err(message) => errors.push(PragmaError { line, message }),
        }
    }
    (pragmas, errors)
}

/// Find brace blocks from the sanitized mask.
fn find_blocks(mask: &[u8], src: &[u8]) -> (Vec<Block>, Option<PragmaError>) {
    let mut blocks: Vec<Block> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (off, &c) in mask.iter().enumerate() {
        if c == b'{' {
            let line = line_at(src, off);
            blocks.push(Block {
                start_line: line,
                end_line: line,
                start_off: off,
                parent: stack.last().copied(),
                name: None,
                mark: Mark::default(),
                stmt_marks: Vec::new(),
                children: Vec::new(),
            });
            let id = blocks.len() - 1;
            if let Some(&p) = stack.last() {
                blocks[p].children.push(id);
            }
            stack.push(id);
        } else if c == b'}' {
            if let Some(id) = stack.pop() {
                blocks[id].end_line = line_at(src, off);
            } else {
                return (
                    blocks,
                    Some(PragmaError {
                        line: line_at(src, off),
                        message: "unbalanced `}` while scanning block structure".into(),
                    }),
                );
            }
        }
    }
    if !stack.is_empty() {
        let line = blocks[stack[0]].start_line;
        return (
            blocks,
            Some(PragmaError {
                line,
                message: "unbalanced `{` while scanning block structure".into(),
            }),
        );
    }
    (blocks, None)
}

/// Function headers: `name ()`, `name()` and `function name`.
fn find_fn_headers(src: &str, mask: &[u8]) -> Vec<(usize, String, usize)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    for (idx, raw) in src.lines().enumerate() {
        let line = idx + 1;
        let sane: String = raw
            .bytes()
            .zip(mask[off..(off + raw.len()).min(mask.len())].iter())
            .map(|(c, &mc)| {
                if mc == b' ' && c != b' ' && c != b'\t' {
                    ' '
                } else {
                    c as char
                }
            })
            .collect();
        let t = sane.trim_start();
        let indent = sane.len() - t.len();
        let mut name: Option<String> = None;
        let mut after: usize = 0;
        if let Some(rest) = t.strip_prefix("function") {
            let r = rest.trim_start();
            let n = r.chars().take_while(|c| is_ident(*c as u8)).count();
            if n > 0 {
                name = Some(r[..n].to_string());
                after = indent + "function".len() + (rest.len() - r.len()) + n;
            }
        }
        if name.is_none() {
            let n = t.chars().take_while(|c| is_ident(*c as u8)).count();
            if n > 0 {
                let head = &t[..n];
                if head.chars().next().map(|c| is_ident_start(c as u8)).unwrap_or(false) {
                    let rest = t[n..].trim_start();
                    if rest.starts_with('(') {
                        let r = rest.trim_start_matches('(').trim_start();
                        if r.starts_with(')') {
                            name = Some(head.to_string());
                            after = indent + n;
                        }
                    }
                }
            }
        }
        if let Some(n) = name {
            out.push((line, n, off + after.min(raw.len())));
        }
        off += raw.len() + 1; // '\n'
    }
    out
}

fn next_code_line(src: &str, after: usize) -> Option<(usize, String)> {
    for (idx, raw) in src.lines().enumerate() {
        let line = idx + 1;
        if line <= after {
            continue;
        }
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        return Some((line, raw.to_string()));
    }
    None
}

fn innermost_block(blocks: &[Block], line: usize) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, b) in blocks.iter().enumerate() {
        if b.start_line <= line && line <= b.end_line {
            best = match best {
                None => Some(i),
                Some(j) => {
                    if blocks[j].start_line <= b.start_line {
                        Some(i)
                    } else {
                        Some(j)
                    }
                }
            };
        }
    }
    best
}

fn block_label(blocks: &[Block], id: usize) -> String {
    match &blocks[id].name {
        Some(n) => format!("fn:{n}"),
        None => format!("block@{}", blocks[id].start_line),
    }
}

/// Build the block tree, bind pragmas (block-inherited, lexical), and
/// return the blocks, statement marks, file default and parse errors.
fn scan_regions(src: &str) -> Scanned {
    let (mask, mut errors) = sanitize(src.as_bytes());
    let (mut blocks, berr) = find_blocks(&mask, src.as_bytes());
    if let Some(e) = berr {
        errors.push(e);
    }
    for (line, name, off) in find_fn_headers(src, &mask) {
        if let Some(id) = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.start_off >= off)
            .min_by_key(|(_, b)| b.start_off)
            .map(|(i, _)| i)
        {
            if blocks[id].name.is_none() && blocks[id].start_line >= line {
                blocks[id].name = Some(name);
            }
        }
    }

    let (pragmas, perr) = parse_pragmas(src);
    errors.extend(perr);
    let mut file_default: Option<FileDefault> = None;
    let mut stmt_marks: Vec<(usize, Mode)> = Vec::new();

    for p in pragmas {
        let Some(dir) = p.dir else { continue };
        if p.default {
            // File-scope only: refuse a default inside a block (a default
            // that looks block-scoped would be a silent whole-file change).
            if innermost_block(&blocks, p.line).is_some() {
                errors.push(PragmaError {
                    line: p.line,
                    message: "`#@shader default` is file-scoped; place it before the first block"
                        .into(),
                });
                continue;
            }
            let (mode, precision, precision_explicit) = match dir {
                Directive::Mode { mode, precision, precision_explicit } => {
                    (mode, precision, precision_explicit)
                }
                Directive::FallbackCpu => {
                    errors.push(PragmaError {
                        line: p.line,
                        message: "`default` supports exact|approx=… only (not fallback=cpu)".into(),
                    });
                    continue;
                }
            };
            match file_default {
                Some(prev) if prev.mode != mode || prev.precision != precision => {
                    errors.push(PragmaError {
                        line: p.line,
                        message: format!(
                            "conflicting file default (previous at line {})",
                            prev.line
                        ),
                    })
                }
                Some(_) => {}
                None => {
                    file_default = Some(FileDefault { mode, precision, precision_explicit, line: p.line })
                }
            }
            continue;
        }
        let Some((next_line, _text)) = next_code_line(src, p.line) else {
            errors.push(PragmaError {
                line: p.line,
                message: "pragma is not followed by a block or statement".into(),
            });
            continue;
        };
        // The next syntactic block: a `{` opening on/just after the next
        // code line (a function body or an explicit block).
        let block_id = blocks
            .iter()
            .enumerate()
            .find(|(_, b)| b.start_line >= next_line && b.start_line <= next_line + 2)
            .map(|(i, _)| i);
        if let Some(id) = block_id {
            match dir {
                Directive::Mode { mode, precision, precision_explicit } => {
                    if let Some(prev) = blocks[id].mark.mode {
                        if prev != mode || blocks[id].mark.precision != precision {
                            errors.push(PragmaError {
                                line: p.line,
                                message: format!(
                                    "conflicting pragma on {} (previous #@shader {} at line {})",
                                    block_label(&blocks, id),
                                    prev.as_str(),
                                    blocks[id]
                                        .mark
                                        .mode_line
                                        .map(|l| l.to_string())
                                        .unwrap_or_else(|| "?".into())
                                ),
                            });
                        }
                    } else {
                        blocks[id].mark.mode = Some(mode);
                        blocks[id].mark.precision = precision;
                        blocks[id].mark.precision_explicit = precision_explicit;
                        blocks[id].mark.mode_line = Some(p.line);
                    }
                }
                Directive::FallbackCpu => {
                    blocks[id].mark.fallback_cpu = true;
                    blocks[id].mark.fallback_line = Some(p.line);
                }
            }
        } else {
            // Per-statement escape hatch (a fallback cannot attach to a
            // statement: there is no precision to back off from).
            match dir {
                Directive::Mode { mode, .. } => {
                    stmt_marks.push((next_line, mode));
                    if let Some(id) = innermost_block(&blocks, next_line) {
                        blocks[id].stmt_marks.push((next_line, mode));
                    }
                }
                Directive::FallbackCpu => errors.push(PragmaError {
                    line: p.line,
                    message: "`fallback=cpu` binds a block, not a single statement".into(),
                }),
            }
        }
    }
    Scanned { blocks, stmt_marks, file_default, errors }
}

struct Scanned {
    blocks: Vec<Block>,
    stmt_marks: Vec<(usize, Mode)>,
    file_default: Option<FileDefault>,
    errors: Vec<PragmaError>,
}

// ── IR facts for one function ──────────────────────────────────────

#[derive(Debug, Default)]
struct Facts {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    calls: BTreeSet<String>,
    /// Host effects make a region non-shader (never GPU-lowered).
    impure: Option<&'static str>,
    div_mod: bool,
    bits: bool,
    pow: bool,
    /// Integer literal magnitudes at/over the i32 bound (i64-only).
    wide_literals: Vec<i64>,
    /// Arithmetic variables used in an overflow-sensitive op.
    unknown_width: BTreeSet<String>,
    /// Variables in the program's Float type verdicts that this region
    /// touches.
    floats: BTreeSet<String>,
    /// The region shells out to `bc` (arbitrary precision).
    uses_bc: bool,
}

impl Facts {
    fn impure(&mut self, why: &'static str) {
        if self.impure.is_none() {
            self.impure = Some(why);
        }
    }
    fn read(&mut self, n: &str) {
        if !n.is_empty() {
            self.reads.insert(n.to_string());
        }
    }
    fn write(&mut self, n: &str) {
        if !n.is_empty() {
            self.writes.insert(n.to_string());
        }
    }
}

fn note_bc(s: &str, f: &mut Facts) {
    // `bc` as a command word (never as a substring of another identifier).
    if s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .any(|w| w == "bc")
    {
        f.uses_bc = true;
    }
}

fn facts_stmt(s: &IrStmt, f: &mut Facts) {
    match s {
        IrStmt::Output { value, .. } => facts_expr(value, f),
        IrStmt::WriteFile { path, content, .. } => {
            facts_expr(path, f);
            facts_expr(content, f);
            f.impure("file-write");
        }
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                f.write(&t.var);
                for i in &t.indices {
                    facts_expr(i, f);
                }
            }
            facts_expr(expr, f);
        }
        IrStmt::Declare { vars, init, .. } => {
            for d in vars {
                f.write(&d.name);
            }
            if let Some(e) = init {
                facts_expr(e, f);
            }
        }
        IrStmt::DeclareArray { var, elements, .. } => {
            f.write(var);
            for e in elements {
                facts_expr(e, f);
            }
            f.impure("array-store");
        }
        IrStmt::If { cond, then, elsifs, else_ } => {
            facts_expr(cond, f);
            for s in then {
                facts_stmt(s, f);
            }
            for (c, b) in elsifs {
                facts_expr(c, f);
                for s in b {
                    facts_stmt(s, f);
                }
            }
            for s in else_ {
                facts_stmt(s, f);
            }
        }
        IrStmt::While { cond, body } | IrStmt::DoWhile { cond, body, .. } => {
            facts_expr(cond, f);
            for s in body {
                facts_stmt(s, f);
            }
        }
        IrStmt::For { var, iter, body } => {
            f.write(var);
            facts_expr(iter, f);
            for s in body {
                facts_stmt(s, f);
            }
        }
        IrStmt::ForInit { init, cond, step, body } => {
            for s in init {
                facts_stmt(s, f);
            }
            facts_expr(cond, f);
            for s in step {
                facts_stmt(s, f);
            }
            for s in body {
                facts_stmt(s, f);
            }
        }
        IrStmt::Case { discriminant, clauses } => {
            facts_expr(discriminant, f);
            for c in clauses {
                for s in &c.body {
                    facts_stmt(s, f);
                }
            }
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => {
            for s in b {
                facts_stmt(s, f);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            for s in inner {
                facts_stmt(s, f);
            }
            for r in redirects {
                facts_expr(&r.target, f);
            }
            f.impure("redirect");
        }
        IrStmt::Pipeline { stages, capture, cmd_str, .. } => {
            if let Some(cs) = cmd_str {
                note_bc(cs, f);
            }
            for st in stages {
                for s in st {
                    facts_stmt(s, f);
                }
            }
            if capture.is_some() {
                f.impure("capture");
            }
        }
        IrStmt::Exec { cmd, args, capture, redirects, env } => {
            facts_expr(cmd, f);
            for a in args {
                facts_expr(a, f);
            }
            for e in env {
                facts_expr(&e.1, f);
            }
            if let IrExpr::Str(c, _) = cmd {
                note_bc(c, f);
            }
            if let Some(v) = capture {
                f.write(v);
                f.impure("capture");
            }
            if !redirects.is_empty() {
                f.impure("file-write");
            }
            // `putb N` is the fragment stage's output byte; a device draw is
            // GPU-owned work, not a host effect.
            let cmd_name = match cmd {
                IrExpr::Str(s, _) | IrExpr::Ident(s) | IrExpr::Var(s, _) => Some(s.as_str()),
                _ => None,
            };
            match cmd_name {
                Some("putb") if capture.is_none() && redirects.is_empty() => {
                    f.write("putb");
                }
                Some(c) if DRAW_CALLS.contains(&c) || c == "fb_present" => {
                    f.calls.insert(c.to_string());
                }
                _ => f.impure("exec"),
            }
        }
        IrStmt::Expr(e) => facts_expr(e, f),
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(e) = e {
                facts_expr(e, f);
            }
        }
        IrStmt::Die { .. } | IrStmt::Warn { .. } | IrStmt::Require(_) | IrStmt::RawText(_) => {
            f.impure("host-node")
        }
        IrStmt::Asm { .. } | IrStmt::Goto(_) | IrStmt::Label(_) => f.impure("host-node"),
        IrStmt::SetChildError(e) => {
            facts_expr(e, f);
            f.impure("host-status");
        }
        IrStmt::Function { name, body, .. } => {
            f.calls.insert(name.clone());
            for s in body {
                facts_stmt(s, f);
            }
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            for s in body {
                facts_stmt(s, f);
            }
            for e in excepts {
                for s in &e.body {
                    facts_stmt(s, f);
                }
            }
            for s in else_body {
                facts_stmt(s, f);
            }
            for s in finally_body {
                facts_stmt(s, f);
            }
        }
        _ => f.impure("unsupported-stmt"),
    }
}

fn facts_expr(e: &IrExpr, f: &mut Facts) {
    match e {
        IrExpr::Int(_) | IrExpr::Bool(_) | IrExpr::Range { .. } => {}
        IrExpr::Str(s, _) | IrExpr::RawExpr(s) => facts_tokens(s, f),
        IrExpr::Var(v, _) | IrExpr::Ident(v) => f.read(v),
        IrExpr::Index { var, key } => {
            f.read(var);
            facts_expr(key, f);
        }
        IrExpr::BinOp { lhs, rhs, op } => {
            use crate::ir::BinOpKind::*;
            match op {
                Div | Mod => f.div_mod = true,
                BitAnd | BitOr | BitXor | ShiftL | ShiftR => f.bits = true,
                Pow => f.pow = true,
                _ => {}
            }
            facts_expr(lhs, f);
            facts_expr(rhs, f);
        }
        IrExpr::Call { func, args } => {
            f.calls.insert(func.clone());
            match (func.as_str(), args.as_slice()) {
                ("getVar", [IrExpr::Str(n, _)]) => f.read(n),
                ("param", [IrExpr::Str(op, _), IrExpr::Str(n, _)]) if op.is_empty() => f.read(n),
                ("putb", _) => f.write("putb"),
                ("exec", _) | ("builtin", _) => {
                    let cmd = match args.first() {
                        Some(IrExpr::Str(s, _)) | Some(IrExpr::Ident(s)) => Some(s.clone()),
                        _ => None,
                    };
                    match cmd.as_deref() {
                        // `putb N` is the fragment stage's output byte.
                        Some("putb") => f.write("putb"),
                        // A device draw/present: GPU-owned work, not a host effect.
                        Some(c) if DRAW_CALLS.contains(&c) || c == "fb_present" => {
                            f.calls.insert(c.to_string());
                        }
                        Some(c) => {
                            note_bc(c, f);
                            f.impure("exec");
                        }
                        None => f.impure("exec"),
                    }
                    for a in args {
                        facts_expr(a, f);
                    }
                }
                _ => {}
            }
            for a in args {
                facts_expr(a, f);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            facts_expr(obj, f);
            for a in args {
                facts_expr(a, f);
            }
        }
        IrExpr::Capture { expr, .. } => {
            f.impure("capture");
            facts_expr(expr, f);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            facts_expr(cond, f);
            facts_expr(then, f);
            facts_expr(else_, f);
        }
        IrExpr::DefinedOr { expr, default } => {
            facts_expr(expr, f);
            facts_expr(default, f);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(s) => facts_tokens(s, f),
                    crate::ir::InterpPart::Expr(x) => facts_expr(x, f),
                }
            }
        }
        IrExpr::Array(xs) => {
            for x in xs {
                facts_expr(x, f);
            }
        }
        IrExpr::ArrayComp { var, iter, elem, cond } => {
            f.write(var);
            facts_expr(iter, f);
            facts_expr(elem, f);
            if let Some(c) = cond {
                facts_expr(c, f);
            }
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                facts_expr(v, f);
            }
        }
        IrExpr::Splice(x) => facts_expr(x, f),
        IrExpr::Arith(a, _) => facts_arith(a, f),
        IrExpr::Arrow(_) | IrExpr::Lambda { .. } => f.impure("nested-function"),
        IrExpr::Ext(_) => f.impure("opaque-node"),
        IrExpr::Regex { .. } | IrExpr::Json(_) => {}
        _ => f.impure("unsupported-expr"),
    }
}

fn facts_arith(a: &ArithAst, f: &mut Facts) {
    match a {
        ArithAst::Num(n) => {
            let v = *n as i128;
            if !(I32_MIN..=I32_MAX).contains(&v) {
                f.wide_literals.push(*n);
            }
        }
        ArithAst::Var(v) | ArithAst::Ident(v) => f.read(v),
        ArithAst::Index { var, key } => {
            f.read(var);
            facts_arith(key, f);
        }
        ArithAst::Bin { op, lhs, rhs } => {
            match op.as_str() {
                "/" | "%" => {
                    f.div_mod = true;
                    for side in [lhs, rhs] {
                        collect_unknown_width(side, f);
                    }
                }
                "*" | "**" | "<<" | ">>" => {
                    if op == "**" {
                        f.pow = true;
                    }
                    for side in [lhs, rhs] {
                        collect_unknown_width(side, f);
                    }
                }
                "&" | "|" | "^" => {
                    f.bits = true;
                    for side in [lhs, rhs] {
                        collect_unknown_width(side, f);
                    }
                }
                _ => {}
            }
            facts_arith(lhs, f);
            facts_arith(rhs, f);
        }
        ArithAst::Un { op, arg } => {
            if op == "~" {
                f.bits = true;
            }
            facts_arith(arg, f);
        }
        ArithAst::Cond { test, then, else_ } => {
            facts_arith(test, f);
            facts_arith(then, f);
            facts_arith(else_, f);
        }
        ArithAst::Assign { var, rhs, .. } => {
            f.write(var);
            facts_arith(rhs, f);
        }
        ArithAst::IncDec { var, .. } => {
            f.read(var);
            f.write(var);
        }
        ArithAst::Cast { arg, .. } => facts_arith(arg, f),
        ArithAst::Sizeof(_) => {}
    }
}

/// Record vars whose magnitude is unknown in an overflow-sensitive
/// position. (The interval verdict is applied later; this only collects
/// candidates.)
fn collect_unknown_width(a: &ArithAst, f: &mut Facts) {
    match a {
        ArithAst::Var(v) | ArithAst::Ident(v) => {
            f.unknown_width.insert(v.clone());
        }
        ArithAst::Index { var, key } => {
            f.unknown_width.insert(var.clone());
            collect_unknown_width(key, f);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            collect_unknown_width(lhs, f);
            collect_unknown_width(rhs, f);
        }
        ArithAst::Un { arg, .. } => collect_unknown_width(arg, f),
        ArithAst::Cond { test, then, else_ } => {
            collect_unknown_width(test, f);
            collect_unknown_width(then, f);
            collect_unknown_width(else_, f);
        }
        ArithAst::Cast { arg, .. } => collect_unknown_width(arg, f),
        ArithAst::Assign { rhs, .. } => collect_unknown_width(rhs, f),
        _ => {}
    }
}

/// `$name` / `${name}` plus bare bridge identifiers — a string in a stage
/// body is not a variable, but bridge names and `$`-marked names are reads.
fn facts_tokens(s: &str, f: &mut Facts) {
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '$' {
            let mut j = i + 1;
            if j < cs.len() && cs[j] == '{' {
                j += 1;
            }
            let start = j;
            while j < cs.len() && (cs[j].is_ascii_alphanumeric() || cs[j] == '_') {
                j += 1;
            }
            if j > start {
                f.read(&cs[start..j].iter().collect::<String>());
            }
            i = j.max(i + 1);
            continue;
        }
        if cs[i].is_ascii_alphabetic() || cs[i] == '_' {
            // A bare word in a STRING is text, not a variable: `snd="damage"`
            // is not a read of the `damage` bridge. Bridge reads that matter
            // reach us as `$name` interpolation or as `Var`/`Arith` nodes.
            let mut j = i;
            while j < cs.len() && (cs[j].is_ascii_alphanumeric() || cs[j] == '_') {
                j += 1;
            }
            i = j;
            continue;
        }
        i += 1;
    }
}

/// Bridges that reach the shader through a float conversion (integer
/// value → `float(...)/1000.0` varying/attribute → `int(x*1000.0)`).
/// Reading one makes an "exact" claim unprovable inside the shader.
const FLOAT_PROVENANCE_FRAGMENT: &[&str] = &[
    "uv_x", "uv_y", "vcolor_r", "vcolor_g", "vcolor_b", "tex_r", "tex_g", "tex_b", "cr_r",
    "cr_g", "cr_b", "cr_a",
];

fn float_provenance(facts: &Facts) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for r in facts.reads.iter().chain(facts.writes.iter()) {
        if FLOAT_PROVENANCE_FRAGMENT.contains(&r.as_str()) || VERTEX_BRIDGES.contains(&r.as_str()) {
            out.insert(r.clone());
        }
    }
    out
}

fn is_stage_shaped(facts: &Facts) -> bool {
    let writes_stage = facts.writes.contains("putb")
        || VERTEX_OUTPUTS.iter().any(|o| facts.writes.contains(*o));
    let reads_bridge = facts
        .reads
        .iter()
        .any(|r| FRAGMENT_BRIDGES.contains(&r.as_str()) || VERTEX_BRIDGES.contains(&r.as_str()));
    (writes_stage || reads_bridge) && facts.impure.is_none()
}

fn is_draw_fn(facts: &Facts) -> bool {
    facts
        .calls
        .iter()
        .any(|c| DRAW_CALLS.contains(&c.as_str()) || c == "fb_present")
}

/// Integer bridges whose magnitude is bound by the raster domain, not by
/// program data: their width cannot overflow i32.
const EXACT_INT_BRIDGES: &[&str] = &["frag_x", "frag_y", "damage"];

/// Does an expression compute a `bc` result (arbitrary precision)?
fn expr_uses_bc(e: &IrExpr) -> bool {
    match e {
        IrExpr::Call { func, args } => {
            if func == "exec" || func == "builtin" {
                if let Some(IrExpr::Str(c, _)) = args.first() {
                    if c.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
                        .any(|w| w == "bc")
                    {
                        return true;
                    }
                }
            }
            args.iter().any(expr_uses_bc)
        }
        IrExpr::Capture { expr, .. } => expr_uses_bc(expr),
        IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
            crate::ir::InterpPart::Expr(x) => expr_uses_bc(x),
            crate::ir::InterpPart::Lit(_) => false,
        }),
        IrExpr::BinOp { lhs, rhs, .. } => expr_uses_bc(lhs) || expr_uses_bc(rhs),
        IrExpr::MethodCall { obj, args, .. } => expr_uses_bc(obj) || args.iter().any(expr_uses_bc),
        IrExpr::Ternary { cond, then, else_ } => {
            expr_uses_bc(cond) || expr_uses_bc(then) || expr_uses_bc(else_)
        }
        IrExpr::DefinedOr { expr, default } => expr_uses_bc(expr) || expr_uses_bc(default),
        IrExpr::Array(xs) => xs.iter().any(expr_uses_bc),
        IrExpr::Arrow(body) => body.iter().any(stmt_uses_bc_deep),
        IrExpr::Lambda { body, .. } => body.iter().any(stmt_uses_bc_deep),
        IrExpr::Arith(_, _) | _ => false,
    }
}

/// Variables anywhere in the program assigned from a `bc` capture. A shader
/// region that reads one is arbitrary-precision-provenance.
fn collect_bc_vars(stmts: &[IrStmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                if expr_uses_bc(expr) {
                    for t in targets {
                        out.insert(t.var.clone());
                    }
                }
            }
            IrStmt::Pipeline { capture: Some(v), cmd_str, stages, .. } => {
                let bc = cmd_str.as_deref().map(|s| {
                    s.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
                        .any(|w| w == "bc")
                }) == Some(true)
                    || stages.iter().flatten().any(stmt_uses_bc);
                if bc {
                    out.insert(v.clone());
                }
            }
            IrStmt::Exec { capture: Some(v), cmd, .. } => {
                if let IrExpr::Str(c, _) = cmd {
                    if c == "bc" {
                        out.insert(v.clone());
                    }
                }
            }
            IrStmt::Function { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Block(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => collect_bc_vars(body, out),
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_bc_vars(then, out);
                for (_, b) in elsifs {
                    collect_bc_vars(b, out);
                }
                collect_bc_vars(else_, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. } => collect_bc_vars(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_bc_vars(&c.body, out);
                }
            }
            IrStmt::Try { body, excepts, else_body, finally_body } => {
                collect_bc_vars(body, out);
                for e in excepts {
                    collect_bc_vars(&e.body, out);
                }
                collect_bc_vars(else_body, out);
                collect_bc_vars(finally_body, out);
            }
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_bc_vars(st, out);
                }
            }
            _ => {}
        }
    }
}

fn stmt_uses_bc(s: &IrStmt) -> bool {
    match s {
        IrStmt::Exec { cmd, .. } => matches!(cmd, IrExpr::Str(c, _) if c == "bc"),
        _ => false,
    }
}

/// Does a statement (recursively) run `bc`? Pipeline stages are Arrow
/// closures, so the walk has to go through expression bodies too.
fn stmt_uses_bc_deep(s: &IrStmt) -> bool {
    if stmt_uses_bc(s) {
        return true;
    }
    stmt_exprs(s).into_iter().any(expr_uses_bc)
}

/// The scalar expressions and nested statement bodies of a statement.
fn stmt_exprs(s: &IrStmt) -> Vec<&IrExpr> {
    match s {
        IrStmt::Output { value, .. } => vec![value],
        IrStmt::WriteFile { path, content, .. } => vec![path, content],
        IrStmt::Assign { expr, .. } => vec![expr],
        IrStmt::Declare { init: Some(e), .. } => vec![e],
        IrStmt::DeclareArray { elements, .. } => elements.iter().collect(),
        IrStmt::If { cond, .. } => vec![cond],
        IrStmt::While { cond, .. } => vec![cond],
        IrStmt::DoWhile { cond, .. } => vec![cond],
        IrStmt::For { iter, .. } => vec![iter],
        IrStmt::ForInit { cond, .. } => vec![cond],
        IrStmt::Case { discriminant, .. } => vec![discriminant],
        IrStmt::Exec { cmd, args, .. } => {
            let mut v = vec![cmd];
            v.extend(args);
            v
        }
        IrStmt::Expr(e) => vec![e],
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) | IrStmt::SetChildError(e) => vec![e],
        _ => Vec::new(),
    }
}

/// Which function bodies exist in the program (recursively).
fn collect_fn_bodies(stmts: &[IrStmt], out: &mut BTreeMap<String, Vec<IrStmt>>) {
    for s in stmts {
        match s {
            IrStmt::Function { name, body, .. } => {
                out.insert(name.clone(), body.clone());
                collect_fn_bodies(body, out);
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_fn_bodies(then, out);
                for (_, b) in elsifs {
                    collect_fn_bodies(b, out);
                }
                collect_fn_bodies(else_, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Block(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => collect_fn_bodies(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_fn_bodies(&c.body, out);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_fn_bodies(st, out);
                }
            }
            IrStmt::Try { body, excepts, else_body, finally_body } => {
                collect_fn_bodies(body, out);
                for e in excepts {
                    collect_fn_bodies(&e.body, out);
                }
                collect_fn_bodies(else_body, out);
                collect_fn_bodies(finally_body, out);
            }
            _ => {}
        }
    }
}

// ── the analysis ───────────────────────────────────────────────────

/// What a block's inheritance chain resolves to.
struct Effective {
    mode: Option<Mode>,
    precision: Option<Precision>,
    precision_explicit: bool,
    fallback_cpu: bool,
    origin: Origin,
    fallback_line: Option<usize>,
}

fn effective(
    blocks: &[Block],
    id: usize,
    file_default: Option<FileDefault>,
) -> Effective {
    // nearest mode mark, walking up
    let mut mode = None;
    let mut precision = None;
    let mut precision_explicit = false;
    let mut origin = Origin::PolicyDefault("no-pragma");
    let mut cur = Some(id);
    while let Some(b) = cur {
        if let Some(m) = blocks[b].mark.mode {
            mode = Some(m);
            precision = blocks[b].mark.precision;
            precision_explicit = blocks[b].mark.precision_explicit;
            origin = if b == id {
                Origin::OwnPragma(blocks[b].mark.mode_line.unwrap_or(blocks[b].start_line))
            } else {
                Origin::Inherited {
                    from: block_label(blocks, b),
                    line: blocks[b].mark.mode_line.unwrap_or(blocks[b].start_line),
                }
            };
            break;
        }
        cur = blocks[b].parent;
    }
    if mode.is_none() {
        if let Some(d) = file_default {
            mode = Some(d.mode);
            precision = d.precision;
            precision_explicit = d.precision_explicit;
            origin = Origin::FileDefault(d.line);
        }
    }
    // nearest fallback mark, walking up
    let mut fallback_cpu = false;
    let mut fallback_line = None;
    let mut cur = Some(id);
    while let Some(b) = cur {
        if blocks[b].mark.fallback_cpu {
            fallback_cpu = true;
            fallback_line = blocks[b].mark.fallback_line;
            break;
        }
        cur = blocks[b].parent;
    }
    Effective { mode, precision, precision_explicit, fallback_cpu, origin, fallback_line }
}

/// The strictest mark in a block's subtree (an inner `exact` raises the
/// enclosing region). Returns (mode, precision, line, fallback).
fn subtree_mark(blocks: &[Block], id: usize) -> Option<(Mode, Option<Precision>, usize, bool)> {
    let mut best: Option<(Mode, Option<Precision>, usize, bool)> = None;
    if let Some(m) = blocks[id].mark.mode {
        best = Some((
            m,
            blocks[id].mark.precision,
            blocks[id].mark.mode_line.unwrap_or(blocks[id].start_line),
            blocks[id].mark.fallback_cpu,
        ));
    }
    for &(l, m) in &blocks[id].stmt_marks {
        if best.map(|(bm, ..)| m > bm).unwrap_or(true) {
            best = Some((m, None, l, blocks[id].mark.fallback_cpu));
        }
    }
    for &c in &blocks[id].children {
        if let Some((m, p, l, fb)) = subtree_mark(blocks, c) {
            best = match best {
                None => Some((m, p, l, fb)),
                Some((bm, bp, bl, bfb)) => {
                    if m > bm {
                        Some((m, p, l, fb))
                    } else {
                        Some((bm, bp, bl, bfb || fb))
                    }
                }
            };
        }
    }
    // A fallback mark (even without a mode) counts as a subtree fact.
    if let Some(bm) = best {
        if !bm.3 && blocks[id].mark.fallback_cpu {
            best = Some((bm.0, bm.1, bm.2, true));
        }
    }
    best
}

/// Analyze `src` against `prog`, reading device caps from the environment.
pub fn analyze_src(src: &str, prog: &IrProgram, gpu_mode: bool) -> Report {
    analyze_src_caps(src, prog, gpu_mode, Caps::from_env())
}

/// Analyze with explicit device capabilities (tests, drivers).
pub fn analyze_src_caps(src: &str, prog: &IrProgram, gpu_mode: bool, caps: Caps) -> Report {
    let Scanned { blocks, stmt_marks, file_default, errors } = scan_regions(src);

    let mut fns = BTreeMap::new();
    collect_fn_bodies(&prog.stmts, &mut fns);
    for sub in &prog.subs {
        fns.entry(sub.name.clone()).or_insert_with(|| sub.body.clone());
    }
    let mut bc_vars: BTreeSet<String> = BTreeSet::new();
    collect_bc_vars(&prog.stmts, &mut bc_vars);

    // Interval verdicts for the width check (bash i64 wrapping semantics).
    let ranges = crate::shir::analyze_var_ranges(prog);
    let types = if prog.var_types.is_empty() {
        crate::shir::analyze_var_types(prog)
    } else {
        prog.var_types.clone()
    };
    let float_typed: BTreeSet<String> = types
        .into_iter()
        .filter(|(_, t)| matches!(t, crate::ir::IrType::Float(_)))
        .map(|(n, _)| n)
        .collect();

    let mut regions: Vec<Region> = Vec::new();
    let mut fn_hints: BTreeMap<String, (Mode, Verdict)> = BTreeMap::new();
    let mut reported_blocks: BTreeSet<usize> = BTreeSet::new();

    for (id, b) in blocks.iter().enumerate() {
        let Some(name) = b.name.clone() else { continue };
        reported_blocks.insert(id);
        let eff = effective(&blocks, id, file_default);
        let sub = subtree_mark(&blocks, id);

        let body = fns.get(&name).cloned().unwrap_or_default();
        let mut facts = Facts::default();
        for s in &body {
            facts_stmt(s, &mut facts);
        }
        for v in &facts.reads {
            if float_typed.contains(v) {
                facts.floats.insert(v.clone());
            }
        }
        if facts.reads.iter().any(|r| bc_vars.contains(r)) {
            facts.uses_bc = true;
        }
        let stage = is_stage_shaped(&facts);
        let draw = is_draw_fn(&facts);
        let provenance = float_provenance(&facts);

        // A mark on a descendant raises the requirement.
        let mut req_mode = eff.mode;
        let mut req_precision = eff.precision;
        let mut req_precision_explicit = eff.precision_explicit;
        let mut raised_by = None;
        let mut fallback_cpu = eff.fallback_cpu;
        if let Some((m, p, l, fb)) = sub {
            fallback_cpu |= fb;
            if req_mode.map(|r| m > r).unwrap_or(true) {
                if eff.mode != Some(m) {
                    raised_by = Some(l);
                }
                req_mode = Some(m);
                req_precision = p;
                req_precision_explicit = p.is_some();
            }
        }

        // Default policy when nothing in the chain marked the region.
        let mut origin = eff.origin.clone();
        if req_mode.is_none() {
            if !gpu_mode || (!stage && !draw) {
                origin = Origin::PolicyDefault("cpu-reference");
            } else if draw {
                req_mode = Some(Mode::Approx);
                req_precision = Some(Precision::F32);
                req_precision_explicit = false;
                origin = Origin::PolicyDefault("gpu-draw-default-approx-f32");
            } else {
                let integer_parity = provenance.is_empty()
                    && (facts.div_mod
                        || facts.bits
                        || facts.pow
                        || !facts.wide_literals.is_empty()
                        || !facts.unknown_width.is_empty());
                if integer_parity {
                    req_mode = Some(Mode::Exact);
                    origin = Origin::PolicyDefault("gpu-parity-sensitive-exact");
                } else {
                    req_mode = Some(Mode::Approx);
                    req_precision = Some(Precision::F32);
                    req_precision_explicit = false;
                    origin = Origin::PolicyDefault("gpu-default-approx-f32");
                }
            }
        }
        // An exact requirement has no precision qualifier.
        if req_mode == Some(Mode::Exact) {
            req_precision = None;
            req_precision_explicit = false;
        }

        // Width check against the interval verdicts.
        let mut width_unknown: BTreeSet<String> = BTreeSet::new();
        let mut width_over: BTreeSet<String> = BTreeSet::new();
        for v in &facts.unknown_width {
            if EXACT_INT_BRIDGES.contains(&v.as_str()) {
                continue;
            }
            match ranges.get(v) {
                None => {
                    width_unknown.insert(v.clone());
                }
                Some(&(lo, hi)) => {
                    if lo < I32_MIN || hi > I32_MAX {
                        width_over.insert(v.clone());
                    }
                }
            }
        }
        for v in &facts.floats {
            width_unknown.insert(v.clone());
        }

        let mut notes: Vec<String> = Vec::new();
        let verdict = if !gpu_mode {
            Verdict::CpuExact
        } else if !stage && !draw {
            Verdict::NotLowered
        } else if req_mode == Some(Mode::Exact) {
            resolve_exact(&facts, &provenance, &width_unknown, &width_over, fallback_cpu, caps, &mut notes)
        } else {
            let precision = req_precision.unwrap_or(Precision::F32);
            resolve_approx(
                precision,
                req_precision_explicit,
                &facts,
                &provenance,
                &width_over,
                stage,
                fallback_cpu,
                caps,
                &mut notes,
            )
        };

        if gpu_mode {
            match &verdict {
                Verdict::Exact(_) => {
                    fn_hints.insert(name.clone(), (Mode::Exact, verdict.clone()));
                }
                Verdict::Approx { .. } => {
                    fn_hints.insert(name.clone(), (Mode::Approx, verdict.clone()));
                }
                _ => {}
            }
        }

        regions.push(Region {
            kind: ScopeKind::Function(name),
            line: b.start_line,
            end_line: b.end_line,
            mode: eff.mode,
            precision: if eff.mode == Some(Mode::Approx) { eff.precision } else { None },
            origin,
            raised_by,
            fallback_cpu,
            verdict,
            notes,
        });
    }

    // Anonymous blocks that carry their own mark (a shader block inside a
    // function) are reported for transparency.
    for (id, b) in blocks.iter().enumerate() {
        if reported_blocks.contains(&id) || b.mark.is_empty() {
            continue;
        }
        let eff = effective(&blocks, id, file_default);
        regions.push(Region {
            kind: ScopeKind::Block,
            line: b.start_line,
            end_line: b.end_line,
            mode: eff.mode,
            precision: eff.precision,
            origin: eff.origin,
            raised_by: None,
            fallback_cpu: eff.fallback_cpu,
            verdict: Verdict::NotLowered,
            notes: vec![if gpu_mode {
                "lowered as part of the enclosing function; the block's mark tightens that function's requirement".into()
            } else {
                "CPU reference path".into()
            }],
        });
    }

    // Per-statement escape hatches (report only — the statement tightens
    // its enclosing function, which the function verdict already reflects).
    for (line, mode) in &stmt_marks {
        regions.push(Region {
            kind: ScopeKind::Statement,
            line: *line,
            end_line: *line,
            mode: Some(*mode),
            precision: None,
            origin: Origin::OwnPragma(*line),
            raised_by: None,
            fallback_cpu: false,
            verdict: if gpu_mode {
                if *mode == Mode::Exact {
                    Verdict::Exact(ExactSemantics::IntegerGlsl32)
                } else {
                    Verdict::Approx { precision: Precision::F32, classes: vec!["statement-approx"] }
                }
            } else {
                Verdict::CpuExact
            },
            notes: Vec::new(),
        });
    }

    regions.sort_by_key(|r| (r.line, r.kind.as_str()));

    Report { gpu_mode, caps, file_default, regions, errors, fn_hints }
}

/// Exact: integer GLSL if i32-safe; otherwise require `shaderInt64`, or
/// `fallback=cpu`, else refuse.
fn resolve_exact(
    facts: &Facts,
    provenance: &BTreeSet<String>,
    width_unknown: &BTreeSet<String>,
    width_over: &BTreeSet<String>,
    fallback_cpu: bool,
    caps: Caps,
    notes: &mut Vec<String>,
) -> Verdict {
    let mut blocking: Vec<String> = Vec::new();
    if let Some(why) = facts.impure {
        blocking.push(format!("host-effect:{why}"));
    }
    if !provenance.is_empty() {
        blocking.push(format!(
            "exact-float-provenance:{}",
            provenance.iter().cloned().collect::<Vec<_>>().join(",")
        ));
    }
    if !facts.floats.is_empty() {
        blocking.push(format!(
            "exact-float-domain:{}",
            facts.floats.iter().cloned().collect::<Vec<_>>().join(",")
        ));
    }
    if facts.uses_bc {
        blocking.push("exact-bc-arbitrary-precision".into());
    }

    let wide = !facts.wide_literals.is_empty() || !width_over.is_empty() || !width_unknown.is_empty();
    if !wide && blocking.is_empty() {
        return Verdict::Exact(ExactSemantics::IntegerGlsl32);
    }
    if !blocking.is_empty() {
        let reason = blocking.join("; ");
        return if fallback_cpu {
            notes.push(format!("{reason} -> CPU (fallback=cpu)"));
            Verdict::FallbackCpu(reason)
        } else {
            Verdict::Refused(format!("{reason} (mark `#@shader fallback=cpu` to use the CPU)"))
        };
    }
    // Wide but otherwise representable: needs 64-bit integer arithmetic.
    let mut detail = Vec::new();
    if !facts.wide_literals.is_empty() {
        detail.push(format!(
            "literals {}",
            facts
                .wide_literals
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    if !width_over.is_empty() {
        detail.push(format!(
            "over-i32:{}",
            width_over.iter().cloned().collect::<Vec<_>>().join(",")
        ));
    }
    if !width_unknown.is_empty() {
        detail.push(format!(
            "width-unknown:{}",
            width_unknown.iter().cloned().collect::<Vec<_>>().join(",")
        ));
    }
    let detail = detail.join(" ");
    if caps.shader_int64 {
        notes.push(format!(
            "exact i64 ({detail}); emits 64-bit integer GLSL (shaderInt64; split-i32 lowering is TODO)"
        ));
        Verdict::Exact(ExactSemantics::IntegerGlsl64)
    } else if fallback_cpu {
        notes.push(format!(
            "exact i64 ({detail}) -> CPU (shaderInt64 missing, fallback=cpu)"
        ));
        Verdict::FallbackCpu(format!("exact-i64-no-shaderInt64:{detail}"))
    } else {
        Verdict::Refused(format!(
            "exact-i64-requires-shaderInt64:{detail} (or mark `#@shader fallback=cpu`)"
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_approx(
    precision: Precision,
    precision_explicit: bool,
    facts: &Facts,
    provenance: &BTreeSet<String>,
    width_over: &BTreeSet<String>,
    stage: bool,
    fallback_cpu: bool,
    caps: Caps,
    notes: &mut Vec<String>,
) -> Verdict {
    let mut classes: Vec<&'static str> = Vec::new();
    if !provenance.is_empty() || !facts.floats.is_empty() {
        classes.push("float-varying-rounding");
    }
    classes.push("rasterization-edge-pixels");
    if stage {
        classes.push("fragment-interpolation");
    }

    match precision {
        Precision::F32 => {
            if facts.uses_bc {
                let reason = "bc arbitrary precision -> CPU (needs explicit approx=f64)".to_string();
                if fallback_cpu {
                    notes.push(format!("{reason} (fallback=cpu)"));
                    Verdict::FallbackCpu(reason)
                } else {
                    Verdict::Refused(format!(
                        "{reason}; or mark `#@shader approx=f64` with `#@shader fallback=cpu`"
                    ))
                }
            } else {
                classes.push("f32-24bit-mantissa");
                if !precision_explicit {
                    notes.push("unqualified approx: precision taken as f32".into());
                }
                Verdict::Approx { precision, classes }
            }
        }
        Precision::F64 => {
            if facts.uses_bc {
                classes.push("bc-to-f64-range-limited");
            }
            if !caps.shader_float64 {
                let reason = "f64 requested -> shaderFloat64 missing".to_string();
                return if fallback_cpu {
                    notes.push(format!("{reason} -> CPU (fallback=cpu)"));
                    Verdict::FallbackCpu(reason)
                } else {
                    Verdict::Refused(format!(
                        "{reason}; add `#@shader fallback=cpu` or use approx=f32"
                    ))
                };
            }
            classes.push("f64-53bit-mantissa");
            Verdict::Approx { precision, classes }
        }
        Precision::I32 => {
            if !facts.wide_literals.is_empty() {
                notes.push(format!(
                    "approx=i32: {} literal(s) exceed i32 range ({}); overflow truncates at runtime",
                    facts.wide_literals.len(),
                    facts
                        .wide_literals
                        .iter()
                        .map(|v| v.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                ));
            }
            if !width_over.is_empty() {
                notes.push(format!(
                    "approx=i32: operand range exceeds i32 ({})",
                    width_over.iter().cloned().collect::<Vec<_>>().join(",")
                ));
            }
            classes.push("i32-32bit-range-checked");
            Verdict::Approx { precision, classes }
        }
        Precision::Fixed { int_bits, frac_bits } => {
            let total = int_bits + frac_bits;
            let lo = -(1i128 << (total - 1));
            let hi = (1i128 << (total - 1)) - 1;
            notes.push(format!(
                "{} range {lo}..={hi} in units of 2^-{frac_bits}; rounding truncates toward zero (bash integer semantics)",
                precision.as_str()
            ));
            classes.push("fixed-point-range");
            Verdict::Approx { precision, classes }
        }
    }
}

// ── tests ──────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn prog_from(src: &str) -> IrProgram {
        // The CLI's shell ingress is `--shir --raw` → ast_to_ir_raw (the
        // same contract `gpu_lift`'s tests use); `ast_to_ir_with_lines`
        // needs one line entry per top-level command and drops functions
        // otherwise.
        let cmds = crate::Parser::new(src).parse().expect("test source must parse");
        crate::shir::ast_to_ir_raw(&cmds)
    }

    fn analyze_caps(src: &str, gpu: bool, caps: Caps) -> Report {
        let prog = prog_from(src);
        analyze_src_caps(src, &prog, gpu, caps)
    }

    fn analyze(src: &str, gpu: bool) -> Report {
        analyze_caps(src, gpu, Caps::default())
    }

    fn region<'a>(r: &'a Report, name: &str) -> &'a Region {
        r.regions
            .iter()
            .find(|x| x.kind == ScopeKind::Function(name.into()))
            .unwrap_or_else(|| panic!("no region {name}: {:?}", r.regions))
    }

    fn caps64() -> Caps {
        Caps { shader_int64: true, shader_float64: true }
    }

    #[test]
    fn parses_all_pragma_forms() {
        let (p, errs) = parse_pragmas(
            "#@shader exact\n#@shader approx\n#@shader approx=f32\n#@shader approx=f64\n\
             #@shader approx=i32\n#@shader approx=fixed:16.16\n#@shader fallback=cpu\n\
             #@shader default exact\n#@shader default approx=f64\n",
        );
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(p.len(), 9);
        assert_eq!(p[0].dir.as_ref().map(|d| matches!(d, Directive::Mode { mode: Mode::Exact, .. })), Some(true));
        assert_eq!(p[6].dir.as_ref().map(|d| matches!(d, Directive::FallbackCpu)), Some(true));
        assert!(p[8].default);
        let (p, errs) = parse_pragmas(
            "#@shader maybe\n#@shader\n#@shader approx=fixed:40.40\n#@shader approx=f16\n\
             #@shader fallback=gpu\n",
        );
        assert!(p.is_empty());
        assert_eq!(errs.len(), 5, "{errs:?}");
        assert!(errs[2].message.contains("1..=32"));
    }

    #[test]
    fn function_pragma_binds_its_own_body_only() {
        let src = "#@shader exact\nf() { x=$((1+2)); }\ng() { y=$((3*4)); }\n";
        let r = analyze(src, true);
        assert_eq!(region(&r, "f").mode, Some(Mode::Exact));
        assert!(matches!(region(&r, "f").origin, Origin::OwnPragma(1)));
        assert_eq!(region(&r, "g").mode, None);
    }

    #[test]
    fn nested_pragma_overrides_and_inherits() {
        let src = "#@shader approx=f64\nf() {\n  x=$((1/2))\n  #@shader approx=f32\n  { y=$((3*4)); }\n}\n";
        let r = analyze(src, true);
        let f = region(&r, "f");
        assert_eq!(f.mode, Some(Mode::Approx));
        assert_eq!(f.precision, Some(Precision::F64));
        let blk = r
            .regions
            .iter()
            .find(|x| x.kind == ScopeKind::Block)
            .expect("inner block reported");
        assert_eq!(blk.precision, Some(Precision::F32));
        assert_eq!(blk.origin, Origin::OwnPragma(4));
    }

    #[test]
    fn inner_exact_raises_enclosing_requirement() {
        let src = "#@shader approx\nf() {\n  #@shader exact\n  { z=$((1+2)); }\n}\n";
        let r = analyze(src, true);
        let f = region(&r, "f");
        assert_eq!(f.mode, Some(Mode::Approx));
        assert_eq!(f.raised_by, Some(3));
    }

    #[test]
    fn file_default_marks_unmarked_functions() {
        let src = "#@shader default approx=f64\nf() { putb $(( frag_x + 1 )); }\n";
        let r = analyze_caps(src, true, caps64());
        assert_eq!(r.file_default.map(|d| d.precision), Some(Some(Precision::F64)));
        assert_eq!(region(&r, "f").mode, Some(Mode::Approx));
        assert_eq!(region(&r, "f").precision, Some(Precision::F64));
        assert!(matches!(region(&r, "f").origin, Origin::FileDefault(1)));
        assert!(matches!(region(&r, "f").verdict, Verdict::Approx { precision: Precision::F64, .. }));
    }

    #[test]
    fn default_inside_block_is_an_error() {
        let src = "f() {\n  #@shader default exact\n  x=$((1+2))\n}\n";
        let r = analyze(src, true);
        assert!(r.errors.iter().any(|e| e.message.contains("file-scoped")));
    }

    #[test]
    fn unbound_pragma_is_an_error() {
        let src = "x=$((1+2))\n#@shader exact\n";
        let r = analyze(src, true);
        assert!(r.errors.iter().any(|e| e.message.contains("not followed")));
    }

    #[test]
    fn conflicting_pragmas_on_one_block_are_reported() {
        let src = "#@shader exact\n#@shader approx\nf() { x=$((1+2)); }\n";
        let r = analyze(src, true);
        assert!(r.errors.iter().any(|e| e.message.contains("conflicting")));
    }

    #[test]
    fn statement_escape_hatch_is_reported_and_tightens() {
        let src = "#@shader approx\nf() {\n  a=$((1+2))\n  #@shader exact\n  b=$((a/2))\n}\n";
        let r = analyze(src, true);
        assert!(r.regions.iter().any(|x| x.kind == ScopeKind::Statement));
        let f = region(&r, "f");
        assert_eq!(f.raised_by, Some(5));
    }

    #[test]
    fn exact_stage_with_float_provenance_is_refused() {
        let src = "#@shader exact\nfrag() {\n  putb $(( uv_x + 1 ))\n}\n";
        let r = analyze(src, true);
        let f = region(&r, "frag");
        assert!(f.verdict.is_refused(), "{:?}", f.verdict);
        assert!(f.verdict.as_str().contains("float-provenance"), "{}", f.verdict.as_str());
        assert!(!r.fn_hints.contains_key("frag"));
    }

    #[test]
    fn exact_i64_needs_capability_or_falls_back() {
        let src = "#@shader exact\nfrag() {\n  putb $(( frag_x * big ))\n}\n";
        // no shaderInt64, no fallback → refused
        let r = analyze(src, true);
        let f = region(&r, "frag");
        assert!(f.verdict.is_refused(), "{:?}", f.verdict);
        assert!(f.verdict.as_str().contains("shaderInt64"), "{}", f.verdict.as_str());
        // fallback=cpu → CPU instead of a refusal
        let src_fb = "#@shader exact\n#@shader fallback=cpu\nfrag() {\n  putb $(( frag_x * big ))\n}\n";
        let r = analyze(src_fb, true);
        let f = region(&r, "frag");
        assert!(f.verdict.is_fallback(), "{:?}", f.verdict);
        assert!(f.fallback_cpu);
        // shaderInt64 present → exact i64 verdict
        let r = analyze_caps(src, true, Caps { shader_int64: true, shader_float64: false });
        let f = region(&r, "frag");
        assert_eq!(f.verdict, Verdict::Exact(ExactSemantics::IntegerGlsl64));
    }

    #[test]
    fn exact_integer_stage_is_accepted() {
        let src = "#@shader exact\nfrag() {\n  putb $(( (frag_x * 3 + 1) % 7 ))\n}\n";
        let r = analyze(src, true);
        let f = region(&r, "frag");
        assert_eq!(f.verdict, Verdict::Exact(ExactSemantics::IntegerGlsl32));
        assert!(r.fn_hints.contains_key("frag"));
    }

    #[test]
    fn approx_f64_requires_float64_capability() {
        let src = "#@shader approx=f64\nfrag() { putb $(( frag_x + 1 )); }\n";
        let r = analyze(src, true);
        let f = region(&r, "frag");
        assert!(f.verdict.is_refused(), "{:?}", f.verdict);
        assert!(f.verdict.as_str().contains("shaderFloat64"));
        let r = analyze_caps(src, true, caps64());
        assert!(matches!(region(&r, "frag").verdict, Verdict::Approx { .. }));
        // fallback=cpu when f64 is unavailable
        let src_fb = "#@shader approx=f64\n#@shader fallback=cpu\nfrag() { putb $(( frag_x + 1 )); }\n";
        let r = analyze(src_fb, true);
        assert!(region(&r, "frag").verdict.is_fallback());
    }

    #[test]
    fn approx_fixed_reports_range_and_rounding() {
        let src = "#@shader approx=fixed:16.16\nfrag() { putb $(( frag_x + 1 )); }\n";
        let r = analyze(src, true);
        let f = region(&r, "frag");
        assert!(matches!(f.verdict, Verdict::Approx { precision: Precision::Fixed { .. }, .. }));
        assert!(f.notes.iter().any(|n| n.contains("rounding")), "{:?}", f.notes);
    }

    #[test]
    fn bc_region_defaults_to_cpu_or_needs_f64() {
        let src = "v=$(echo 'scale=9; 1/3' | bc)\n#@shader approx\nf() { putb $(( frag_x + v )); }\n";
        let r = analyze(src, true);
        let f = region(&r, "f");
        assert!(f.verdict.is_refused(), "{:?}", f.verdict);
        assert!(f.verdict.as_str().contains("bc"), "{}", f.verdict.as_str());
        let src_fb = "v=$(echo 'scale=9; 1/3' | bc)\n#@shader approx\n#@shader fallback=cpu\nf() { putb $(( frag_x + v )); }\n";
        let r = analyze(src_fb, true);
        assert!(region(&r, "f").verdict.is_fallback(), "{:?}", region(&r, "f").verdict);
        // explicit approx=f64 documents the (limited) conversion
        let src64 = "v=$(echo 'scale=9; 1/3' | bc)\n#@shader approx=f64\nf() { putb $(( frag_x + v )); }\n";
        let r = analyze_caps(src64, true, caps64());
        let f = region(&r, "f");
        assert!(matches!(f.verdict, Verdict::Approx { precision: Precision::F64, .. }), "{:?}", f.verdict);
    }

    #[test]
    fn gpu_draw_default_is_approx_and_cpu_mode_changes_nothing() {
        let src = "draw() {\n  fb_blocks 1 2 3\n}\n";
        let gpu = analyze(src, true);
        let d = region(&gpu, "draw");
        assert_eq!(d.mode, None);
        assert!(matches!(d.origin, Origin::PolicyDefault(_)));
        assert!(matches!(d.verdict, Verdict::Approx { .. }), "{:?}", d.verdict);
        let cpu = analyze(src, false);
        assert!(!cpu.gpu_mode);
        assert_eq!(region(&cpu, "draw").verdict, Verdict::CpuExact);
        assert!(cpu.fn_hints.is_empty());
    }

    #[test]
    fn arithmetic_shift_is_not_a_heredoc() {
        // `<<` inside $(( )) is a shift; the block scan must stay balanced.
        let src = "#@shader exact\nf() {\n  m=$(( (1 << 3) | 2 ))\n  putb $m\n}\n";
        let r = analyze(src, true);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(region(&r, "f").mode, Some(Mode::Exact));
    }

    #[test]
    fn unquoted_parameter_expansion_is_not_a_block() {
        let src = "#@shader exact\nf() {\n  putb $(( ${x:-3} + 1 ))\n}\n";
        let r = analyze(src, true);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.regions.iter().any(|x| x.kind == ScopeKind::Function("f".into())));
    }

    #[test]
    fn report_lines_name_precision_and_origin() {
        let src = "#@shader approx=f64\n#@shader fallback=cpu\nfrag() { putb $(( frag_x + 1 )); }\n";
        let r = analyze(src, true);
        let text = r.lines().join("\n");
        assert!(text.contains("precision=f64"), "{text}");
        assert!(text.contains("origin=own:#@shader@line 1"), "{text}");
        assert!(text.contains("fallback=cpu"), "{text}");
        assert!(text.contains("SHADER_FALLBACK"), "{text}");
        assert!(text.contains("SHADER_CAPS shaderInt64=false shaderFloat64=false"), "{text}");
    }
}


