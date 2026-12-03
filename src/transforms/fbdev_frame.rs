//! fbdev-frame — a whole frame written to `/dev/fb0` becomes the device's
//! frame call.
//!
//! ## Need
//!
//! `/dev/fb0` is a linear framebuffer: the node IS the pixel array. A
//! program draws to it the way it would on real hardware —
//!
//!     printf '%s' "$frame" > /dev/fb0      # one frame, four bytes a pixel
//!     printf '%b' "$frame" > /dev/fb0      # … with the shell's escapes decoded
//!
//! — and every backend renders that as a real file write at run time. On a
//! box with no framebuffer that write lands in a regular file (the node
//! `bash-o4 --publish-fb0` publishes); in a transpiled program it is
//! strictly worse than the device call the same program would have emitted
//! had it written `fb_frame "$frame"`. This pass closes that gap: the
//! redirect is rewritten into the call node the parser builds for the
//! direct call, so `fb_call_opt` lowers it in-process.
//!
//! ## Why not the `/dev/fb0/<verb>` spelling
//!
//! A device is not a directory. `/dev/fb0/blocks` is `ENOTDIR` on any real
//! framebuffer, so the `/dev/fb0/<verb>` spelling could only ever be a
//! compiler-private fiction. It is gone: a write to the node carries the FRAME, and the
//! verbs live where they always did — as the `fb_*` primitives the device
//! declares (`fb_blocks`, `fb_overlay`, …), which a program may still name
//! directly.
//!
//! ## What is lifted, and what is refused (REFUSE > GUESS)
//!
//! - The target must be EXACTLY `/dev/fb0`, statically. An interpolated
//!   path (`"$DEV"`) names no device this pass can prove.
//! - `WriteFile { path: "/dev/fb0" }` is the bytes as they are, so the
//!   payload is one `fb_frame` argument.
//! - `printf '%s' X > /dev/fb0` writes exactly X's bytes → `fb_frame(X)`.
//! - `printf '%b' X > /dev/fb0` decodes escapes first → `fb_frame_b(X)`.
//! - `printf 'literal' > /dev/fb0` (no `%`, no backslash) is its own bytes
//!   → `fb_frame("literal")`.
//! - `echo X > /dev/fb0` is REFUSED: echo appends a newline and (in some
//!   shells) decodes `-e` escapes, so the bytes are not X's bytes, and a
//!   frame with an invented trailing byte is worse than a file write.
//! - An append (`>> /dev/fb0`) is a STREAM of writes, not one frame, and
//!   the device contract for a partial stream is not defined here. Refused.
//! - Any other producer (`xxd -r`, `cat file`, a pipeline) is refused: the
//!   payload is not a plain word `fb_call_opt` renders in-process — and it
//!   no longer compiles to a doomed `fopen("/dev/fb0")`. `unlifted_writes`
//!   is what the compiler asks AFTER this pass: every write still standing
//!   is one this pass could not lower, and the C backend turns it into a
//!   `#error` naming the producer and the source LOCATION as `file:line:`
//!   (see `c_backend::shir_to_c_named`). The line is the parser's top-level
//!   `stmt_lines` entry and the file is the basename of the source the
//!   caller read; a statement the parser has no line for says
//!   `file:line unknown:` rather than guessing. A file write that fails at
//!   run time on every box without a framebuffer is a guess; REFUSE > GUESS.
//!
//! ## The READ side
//!
//! The same node also answers. `cat /dev/fb0` lowers to `fb_capture`, so a
//! program can save what it painted without knowing W/H:
//!
//!     cat /dev/fb0 > shot.bin     → fb_capture("shot.bin")   raw pixels
//!     cat /dev/fb0                → fb_capture("/dev/stdout")
//!     cat </dev/fb0               same two, spelled with an input redirect
//!     geom=$(cat /dev/fb0)        → fb_geom()                "W H BPP"
//!
//! The capture form is the geometry query and not the bytes on purpose: a
//! shell variable cannot hold a frame (it stops at the first NUL), while
//! real fbdev answers the geometry by ioctl. Without this a program that
//! writes frames has to hardcode the size it is writing into.
//!
//! ## Gating
//!
//! Only the C backend renders `fb_*` calls in-process. Gated in
//! `transform_applies` to the explicit `c` target (the `fbdev-hexrun`
//! precedent); every other backend keeps the file write, which is correct
//! everywhere the node is a real file.

use std::collections::HashSet;

use crate::ir::{InterpPart, IrExpr, IrStmt, StrStyle};

/// The device node. A closed set of one: `/dev/webgl` was the pre-port
/// spelling of `/dev/fb0/<verb>`, not a framebuffer, and it is not replaced.
const DEVICE: &str = "/dev/fb0";

/// Static text the C hook provably renders in-process (mirrors
/// `word_needs_glob`'s sentinel and `static_needs_shell`'s brace/tilde).
fn static_text_ok(s: &str) -> bool {
    !s.contains("SH2GLOB") && !s.contains('{') && !s.starts_with('~')
}

/// A faithful port of the C backend's `fb_word_one_value` (one value in a
/// C argument position), plus the static-text refusal above. A payload this
/// refuses keeps the file write.
fn payload_direct_ok(e: &IrExpr) -> bool {
    match e {
        IrExpr::Str(s, _) => static_text_ok(s),
        IrExpr::Int(..) | IrExpr::Var(..) | IrExpr::Ident(..) => true,
        IrExpr::Arith(..) => true,
        IrExpr::Index { key, .. } => payload_direct_ok(key),
        IrExpr::Interpolate(parts) => parts.iter().all(|p| match p {
            InterpPart::Lit(s) => static_text_ok(s),
            InterpPart::Expr(x) => payload_direct_ok(x),
        }),
        IrExpr::Capture { .. } => false,
        IrExpr::BinOp { lhs, rhs, .. } => payload_direct_ok(lhs) && payload_direct_ok(rhs),
        IrExpr::Ternary { cond, then, else_ } => {
            payload_direct_ok(cond) && payload_direct_ok(then) && payload_direct_ok(else_)
        }
        IrExpr::DefinedOr { expr, default } => {
            payload_direct_ok(expr) && payload_direct_ok(default)
        }
        IrExpr::Call { func, args } => match func.as_str() {
            "brace" | "listVar" | "arrayItems" | "pipeline" | "capture" => false,
            _ => args.iter().all(payload_direct_ok),
        },
        _ => false,
    }
}

/// Names bound by `printf -v NAME …` anywhere in the program.
///
/// `printf -v` is the shell DECODING bytes into a variable: the same
/// escapes `fb_frame_b` decodes are already applied by the time the write
/// runs, so the compiler cannot see the frame (and a decoded `\0` cannot
/// even survive a C string). A frame written from such a variable is
/// refused for the same reason `xxd -r` is: the bytes are a run-time
/// value, not a statement about the screen. REFUSE > GUESS.
fn printf_v_targets(stmts: &[IrStmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    for st in stmts {
        printf_v_scan(st, &mut out);
    }
    out
}

fn printf_v_scan(st: &IrStmt, out: &mut HashSet<String>) {
    if let IrStmt::Expr(IrExpr::Call { func, args }) = st {
        if func == "exec" || func == "builtin" {
            if let [IrExpr::Str(cmd, _), IrExpr::Array(items)] = args.as_slice() {
                if cmd == "printf"
                    && matches!(items.first(), Some(IrExpr::Str(f, _)) if f == "-v")
                {
                    if let Some(IrExpr::Str(name, _)) = items.get(1) {
                        out.insert(name.clone());
                    }
                }
            }
        }
    }
    let bodies: &[&[IrStmt]] = match st {
        IrStmt::Redirect { inner, .. } => &[inner],
        IrStmt::Block(b)
        | IrStmt::Function { body: b, .. }
        | IrStmt::While { body: b, .. }
        | IrStmt::For { body: b, .. }
        | IrStmt::ForInit { body: b, .. }
        | IrStmt::DoWhile { body: b, .. }
        | IrStmt::Subshell(b)
        | IrStmt::Background(b) => &[b],
        IrStmt::If { then, elsifs, else_, .. } => {
            for st in then.iter() {
                printf_v_scan(st, out);
            }
            for (_, b) in elsifs.iter() {
                for st in b.iter() {
                    printf_v_scan(st, out);
                }
            }
            for st in else_.iter() {
                printf_v_scan(st, out);
            }
            return;
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages.iter() {
                for st in stage.iter() {
                    printf_v_scan(st, out);
                }
            }
            return;
        }
        _ => &[],
    };
    for b in bodies {
        for st in b.iter() {
            printf_v_scan(st, out);
        }
    }
}

/// Is this frame payload a variable a `printf -v` decoded?
fn printf_v_payload(e: &IrExpr, names: &HashSet<String>) -> Option<String> {
    let name = match e {
        IrExpr::Var(n, _) | IrExpr::Ident(n) => n,
        // the frontend's `$name` in a word: `getVar("name")`
        IrExpr::Call { func, args } if func == "getVar" => match args.as_slice() {
            [IrExpr::Str(n, _)] => n,
            _ => return None,
        },
        _ => return None,
    };
    names.contains(name).then(|| name.clone())
}

fn printf_v_message(name: &str, mode: &str) -> String {
    format!(
        "write to {DEVICE} from a `printf -v` variable `${{{name}}}` (mode '{mode}'): \
         the shell decoded its bytes at run time (a decoded NUL cannot survive a \
         C string), so the frame is not known at compile time"
    )
}

/// Is this expression exactly the device node, with no expansion?
pub(crate) fn is_device(e: &IrExpr) -> bool {
    matches!(e, IrExpr::Str(s, _) if s == DEVICE)
}

/// The bytes a `printf` command writes, as (primitive, payload).
///
/// The command reaches the IR as `exec`/`builtin` with `[Str(cmd), Array]`,
/// exactly as `echo "$x"` does elsewhere in the pipeline.
fn printf_payload(inner: &[IrStmt]) -> Option<(&'static str, IrExpr)> {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return None;
    };
    if func != "exec" && func != "builtin" {
        return None;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(items)] = args.as_slice() else {
        return None;
    };
    if cmd != "printf" {
        return None;
    }
    match items.as_slice() {
        // `printf "$x"`: the payload is the format string, so printf would
        // interpret `%` conversions and backslash escapes inside it. Only a
        // literal with neither is provably its own bytes.
        [IrExpr::Str(s, _)] if !s.contains('%') && !s.contains('\\') => {
            Some(("fb_frame", items[0].clone()))
        }
        // `printf '%s' "$x"`: the bytes are exactly the argument.
        [IrExpr::Str(fmt, _), arg] if fmt == "%s" => Some(("fb_frame", arg.clone())),
        // `printf '%b' "$x"`: the shell decodes escapes before writing;
        // `fb_frame_b` performs the same decoding in the device.
        [IrExpr::Str(fmt, _), arg] if fmt == "%b" => Some(("fb_frame_b", arg.clone())),
        // `printf` with no argument, another conversion, or extra words:
        // the bytes are not the payload, or are not one word.
        _ => None,
    }
}

/// Build the call node `fb_frame(<payload>)`, the shape `fb_call_opt`
/// lowers in-process.
fn frame_call(primitive: &str, payload: IrExpr) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".into(),
        args: vec![
            IrExpr::Str(primitive.to_string(), crate::ir::StrStyle::DoubleQuoted),
            IrExpr::Array(vec![payload]),
        ],
    })
}

pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let vn = printf_v_targets(stmts);
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= lift_stmt(st, &vn);
    }
    changed
}

fn lift_stmt(st: &mut IrStmt, vn: &HashSet<String>) -> bool {
    match st {
        // `printf ... > /dev/fb0` — fd 1, write mode, exactly one redirect.
        IrStmt::Redirect { inner, redirects } => {
            // The redirect is decided BEFORE the body is recursed into: a
            // bare `cat /dev/fb0` inside one IS a device read, and lifting
            // it to an unredirected capture first would turn `cat /dev/fb0 >
            // F` into "capture to stdout, then redirect stdout".
            if redirects.len() == 1 {
                let r = &redirects[0];
                let is_frame_write = r.mode == "w"
                    && r.fd.map(|fd| fd == 1).unwrap_or(true)
                    && is_device(&r.target);
                if is_frame_write {
                    if let Some((primitive, payload)) = printf_payload(inner) {
                        if printf_v_payload(&payload, vn).is_none() && payload_direct_ok(&payload) {
                            *st = frame_call(primitive, payload);
                            return true;
                        }
                    }
                }
                // `cat /dev/fb0 > FILE` / `cat </dev/fb0 > FILE`: a read of
                // the node into a file is a capture. The PATH must be static
                // for the same reason the device path must be: an
                // interpolated name is not one this pass can prove.
                let cat_out = r.mode == "w" && cat_device(inner);
                let cat_in = r.mode == "r"
                    && r.fd.map(|fd| fd == 0).unwrap_or(true)
                    && is_device(&r.target)
                    && cat_no_operand(inner);
                if cat_in {
                    *st = frame_call("fb_capture", IrExpr::Str("/dev/stdout".into(), StrStyle::DoubleQuoted));
                    return true;
                }
                if cat_out {
                    if let IrExpr::Str(path, style) = &r.target {
                        let path = IrExpr::Str(path.clone(), style.clone());
                        *st = frame_call("fb_capture", path);
                        return true;
                    }
                }
            }
            lift_vec(inner, vn)
        }
        // `WriteFile { path: "/dev/fb0", content }` — the non-redirect form.
        // The content is the bytes, so no decoding is involved.
        IrStmt::WriteFile { path, content, append } => {
            if *append
                || !is_device(path)
                || printf_v_payload(content, vn).is_some()
                || !payload_direct_ok(content)
            {
                return false;
            }
            let payload = content.clone();
            *st = frame_call("fb_frame", payload);
            true
        }
        // ── the read side ────────────────────────────────────────────
        // `cat /dev/fb0` is a read of the node: the bytes it yields are
        // the pixels the device holds, and the capture of it is the
        // geometry. Both are the same primitive family as the write, so a
        // program's I/O against the node stays in-process.
        IrStmt::Expr(e) => {
            // `cat /dev/fb0` on its own line: the frame goes to stdout, which
            // is where an unredirected cat would have put it.
            if let IrExpr::Call { func, args } = e {
                if func == "exec" || func == "builtin" {
                    if let [IrExpr::Str(cmd, _), IrExpr::Array(items)] = args.as_slice() {
                        if cmd == "cat" && items.len() == 1 && is_device(&items[0]) {
                            *st = frame_call(
                                "fb_capture",
                                IrExpr::Str("/dev/stdout".into(), StrStyle::DoubleQuoted),
                            );
                            return true;
                        }
                    }
                }
            }
            lift_expr(e)
        }
        IrStmt::Assign { expr, .. } => lift_expr(expr),
        // Recurse into every composite body: a frame write nested in an
        // `if`, a loop or a function is still the same write.
        IrStmt::Block(b)
        | IrStmt::Function { body: b, .. }
        | IrStmt::While { body: b, .. }
        | IrStmt::For { body: b, .. }
        | IrStmt::ForInit { body: b, .. }
        | IrStmt::DoWhile { body: b, .. } => lift_vec(b, vn),
        IrStmt::Subshell(b) | IrStmt::Background(b) => lift_vec(b, vn),
        IrStmt::If { then: b, elsifs, else_, .. } => {
            let mut changed = lift_vec(b, vn);
            for (_, eb) in elsifs.iter_mut() {
                changed |= lift_vec(eb, vn);
            }
            changed |= lift_vec(else_, vn);
            changed
        }
        IrStmt::Pipeline { stages, .. } => {
            let mut changed = false;
            for stage in stages.iter_mut() {
                changed |= lift_vec(stage, vn);
            }
            changed
        }
        _ => false,
    }
}

/// `cat /dev/fb0` as a command, exactly: one operand, statically the node.
fn cat_device(inner: &[IrStmt]) -> bool {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return false;
    };
    if func != "exec" && func != "builtin" {
        return false;
    }
    match args.as_slice() {
        [IrExpr::Str(cmd, _), IrExpr::Array(items)] => {
            cmd == "cat" && items.len() == 1 && is_device(&items[0])
        }
        _ => false,
    }
}

/// `cat` with no operand, under an input redirect from the node.
fn cat_no_operand(inner: &[IrStmt]) -> bool {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return false;
    };
    if func != "exec" && func != "builtin" {
        return false;
    }
    match args.as_slice() {
        [IrExpr::Str(cmd, _), IrExpr::Array(items)] => cmd == "cat" && items.is_empty(),
        [IrExpr::Str(cmd, _)] => cmd == "cat",
        _ => false,
    }
}

/// `$(cat /dev/fb0)` → `$(fb_geom())`: the geometry question, in the capture
/// position where a frame's bytes cannot go (a shell string stops at NUL).
fn lift_expr(e: &mut IrExpr) -> bool {
    match e {
        IrExpr::Capture { expr, .. } => {
            if let IrExpr::Arrow(stmts) = expr.as_mut() {
                if cat_device(stmts) {
                    *stmts = vec![IrStmt::Expr(IrExpr::Call {
                        func: "exec".into(),
                        args: vec![
                            IrExpr::Str("fb_geom".into(), StrStyle::DoubleQuoted),
                            IrExpr::Array(vec![]),
                        ],
                    })];
                    return true;
                }
            }
            false
        }
        IrExpr::Call { args, .. } => {
            let mut changed = false;
            for a in args.iter_mut() {
                changed |= lift_expr(a);
            }
            changed
        }
        IrExpr::Array(items) => {
            let mut changed = false;
            for i in items.iter_mut() {
                changed |= lift_expr(i);
            }
            changed
        }
        IrExpr::Interpolate(parts) => {
            let mut changed = false;
            for p in parts.iter_mut() {
                if let InterpPart::Expr(x) = p {
                    changed |= lift_expr(x);
                }
            }
            changed
        }
        IrExpr::BinOp { lhs, rhs, .. } => lift_expr(lhs) | lift_expr(rhs),
        IrExpr::Ternary { cond, then, else_ } => {
            lift_expr(cond) | lift_expr(then) | lift_expr(else_)
        }
        IrExpr::Index { key, .. } => lift_expr(key),
        _ => false,
    }
}

/// Every write to the device node still standing after `transform`, as a
/// one-line description of what produced it.
///
/// The pass cannot report failure (it returns "did I change anything" and
/// runs inside `ast_to_ir`), so the refusal is asked SEPARATELY: whatever is
/// left is precisely what the pass could not prove, and the backend that
/// renders it decides what to do with that. The C backend refuses to
/// generate the program (`#error`), because the alternative is a compiled
/// binary whose only device write is a `fopen` that fails on every box
/// without a framebuffer.
/// `source` names the file the program was read from, so each sentence can
/// point at `file:line:`. `None` keeps the line-only spelling (a caller that
/// has no file — a synthesized program, an A1 round-trip). Every sentence is
/// built line-first, so attaching the file is one rewrite at the end rather
/// than a parameter on every scan arm.
pub fn unlifted_writes(
    stmts: &[IrStmt],
    stmt_lines: &[(usize, usize)],
    source: Option<&str>,
) -> Vec<String> {
    let vn = printf_v_targets(stmts);
    let mut out = Vec::new();
    for (i, st) in stmts.iter().enumerate() {
        // The parser records a line per TOP-LEVEL statement only (the shIR
        // `stmt_lines` markup). A write nested inside a body therefore has
        // no line of its own, and says so ("line unknown") instead of
        // claiming the enclosing statement's first line.
        let line = stmt_lines
            .iter()
            .find(|(idx, _)| *idx == i)
            .map(|(_, line)| *line);
        unlifted_stmt(st, &mut out, &vn, line);
    }
    match source {
        Some(src) => out.into_iter().map(|m| located(src, &m)).collect(),
        None => out,
    }
}

/// `line N: why` -> `file:N: why`; `line unknown: why` -> `file:line unknown:
/// why`. The file is added only when the caller knows it; the absence of a
/// line is never hidden behind a file name that would make it look located.
///
/// The tag carries the file's BASENAME, not the path it was read from. A
/// compiler diagnostic is for the person holding the file (`prog.sh:6:`),
/// the directory is the caller's business, and a harness that pins the
/// sentence cannot embed a temp-directory path that changes per run.
fn located(source: &str, msg: &str) -> String {
    let name = std::path::Path::new(source)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| source.to_string());
    match msg.strip_prefix("line ") {
        Some(rest) => match rest.strip_prefix("unknown: ") {
            Some(tail) => format!("{name}:line unknown: {tail}"),
            None => format!("{name}:{rest}"),
        },
        None => format!("{name}: {msg}"),
    }
}

/// The source-line tag of a refusal sentence: `line N: ` when the parser
/// recorded the statement's line, `line unknown: ` when it did not (a
/// pass-synthesized statement, or a write nested inside a body). Named,
/// never silently omitted.
fn line_tag(line: Option<usize>) -> String {
    match line {
        Some(n) => format!("line {n}: "),
        None => "line unknown: ".to_string(),
    }
}

fn producer(inner: &[IrStmt]) -> String {
    for st in inner {
        if let IrStmt::Expr(IrExpr::Call { func, args }) = st {
            if func == "exec" || func == "builtin" {
                if let Some(IrExpr::Str(cmd, _)) = args.first() {
                    return cmd.clone();
                }
            }
        }
        if let IrStmt::Pipeline { stages, .. } = st {
            return format!("pipeline ({})", stages.len());
        }
    }
    "a statement".into()
}

fn push_once(out: &mut Vec<String>, line: Option<usize>, msg: String) {
    let msg = format!("{}{}", line_tag(line), msg);
    if !out.iter().any(|m| m == &msg) {
        out.push(msg);
    }
}

/// A statically visible word of a command (`Str`); anything computed is not
/// decided here.
fn static_word(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        _ => None,
    }
}

/// Commands whose ARGUMENT is a file the command writes.
///
/// A command argument is not a redirect, so there is nothing for the pass to
/// lift — but a statically visible device path there is still a write to the
/// node, and compiling it is the doomed run-time attempt this pass refuses.
/// ONLY the write position counts, because the read side of this contract is
/// the same syntax: `dd if=/dev/fb0`, `cat /dev/fb0`, `xxd /dev/fb0` and
/// `cp /dev/fb0 out` are READS and must keep compiling.
///
/// A computed operand (`tee "$dev"`, `dd of=$dev`) is NOT guessed at: the
/// path is not visible to the compiler, and refusing every `dd` with a
/// variable `of=` would refuse programs that write ordinary files. Those
/// forms are left as they are, and named as undecided in the changelog.
fn argument_write(cmd: &str, args: &[String]) -> Option<String> {
    match cmd {
        // `tee` writes every file operand (options and `-` are not operands).
        "tee" => {
            let dev = args
                .iter()
                .any(|a| !a.starts_with('-') && a == DEVICE);
            dev.then(|| format!("`tee` (argument `{DEVICE}`)"))
        }
        // `dd of=` is the output file; `if=` is the input and stays a read.
        "dd" => args.iter().find_map(|a| {
            a.strip_prefix("of=")
                .filter(|p| *p == DEVICE)
                .map(|_| format!("`dd` (argument `of={DEVICE}`)"))
        }),
        // the last operand is the destination (`cp /dev/fb0 out` is a read).
        "cp" | "mv" | "install" => match args.last() {
            Some(a) if a == DEVICE && args.len() >= 2 => {
                Some(format!("`{cmd}` (destination `{DEVICE}`)"))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A write the frontend kept as a CALL EXPRESSION rather than an
/// `IrStmt::Redirect`: `redirect(cmd, [{fd, mode, target}])`, which is how a
/// command sits inside `a && b`, `a || b`, a `(...)` body, or any other slot
/// the IR models as an expression. The pass has no expression form to lift
/// to, so these are refused exactly like the statement shapes — otherwise
/// they would compile and only fail when the program runs, which is the
/// `system()`-wrapped `>/dev/fb0` this pass exists to stop.
fn scan_expr(
    e: &IrExpr,
    out: &mut Vec<String>,
    vn: &HashSet<String>,
    line: Option<usize>,
) {
    match e {
        IrExpr::Call { func, args } => {
            if func == "redirect" {
                if let Some(IrExpr::Array(specs)) = args.get(1) {
                    for spec in specs {
                        let IrExpr::Object(props) = spec else { continue };
                        let mut mode = "w".to_string();
                        let mut target = None;
                        for (k, v) in props {
                            match k.as_str() {
                                "mode" => {
                                    if let IrExpr::Str(m, _) = v {
                                        mode = m.clone();
                                    }
                                }
                                "target" => target = Some(v),
                                _ => {}
                            }
                        }
                        let Some(t) = target else { continue };
                        // a READ (`< /dev/fb0`) is the capture side, not a frame
                        if !is_device(t) || mode == "r" {
                            continue;
                        }
                        let body: &[IrStmt] = match args.first() {
                            Some(IrExpr::Arrow(b)) => b,
                            _ => &[],
                        };
                        let msg = if let Some(name) =
                            printf_payload(body).and_then(|(_, p)| printf_v_payload(&p, vn))
                        {
                            printf_v_message(&name, &mode)
                        } else {
                            format!(
                                "write to {DEVICE} from `{}` (mode '{}'): only printf '%s'/'%b' > {DEVICE} is lowered to a frame",
                                producer(body), mode
                            )
                        };
                        push_once(out, line, msg);
                    }
                }
            }
            // A command kept as an expression: its ARGUMENTS are scanned for
            // a device write (`tee /dev/fb0`, `dd of=/dev/fb0`,
            // `cp x /dev/fb0`). Redirects are the `redirect` call above.
            if (func == "exec" || func == "builtin") && args.len() >= 2 {
                if let IrExpr::Str(cmd, _) = &args[0] {
                    let mut words = Vec::new();
                    match &args[1] {
                        IrExpr::Array(items) => {
                            words.extend(items.iter().filter_map(static_word));
                        }
                        other => words.extend(static_word(other)),
                    }
                    for extra in &args[2..] {
                        words.extend(static_word(extra));
                    }
                    if let Some(desc) = argument_write(cmd, &words) {
                        push_once(
                            out,
                            line,
                            format!(
                                "write to {DEVICE} from {desc}: only printf '%s'/'%b' > {DEVICE} is lowered to a frame"
                            ),
                        );
                    }
                }
            }
            for a in args {
                scan_expr(a, out, vn, line);
            }
        }
        IrExpr::Arrow(body) => {
            for st in body.iter() {
                unlifted_stmt(st, out, vn, line);
            }
        }
        IrExpr::Array(items) => {
            for i in items {
                scan_expr(i, out, vn, line);
            }
        }
        IrExpr::Object(props) => {
            for (_, v) in props {
                scan_expr(v, out, vn, line);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_expr(lhs, out, vn, line);
            scan_expr(rhs, out, vn, line);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            scan_expr(cond, out, vn, line);
            scan_expr(then, out, vn, line);
            scan_expr(else_, out, vn, line);
        }
        IrExpr::DefinedOr { expr, default } => {
            scan_expr(expr, out, vn, line);
            scan_expr(default, out, vn, line);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    scan_expr(x, out, vn, line);
                }
            }
        }
        IrExpr::Capture { expr, .. } => scan_expr(expr, out, vn, line),
        IrExpr::Index { key, .. } => scan_expr(key, out, vn, line),
        IrExpr::MethodCall { obj, args, .. } => {
            scan_expr(obj, out, vn, line);
            for a in args {
                scan_expr(a, out, vn, line);
            }
        }
        IrExpr::Ext(n) => {
            for c in n.children() {
                scan_expr(c, out, vn, line);
            }
        }
        _ => {}
    }
}

/// The expression each statement carries, scanned for a device write the
/// statement walk cannot see. Bodies are not re-entered here —
/// `unlifted_stmt` owns that traversal — so nothing is visited twice.
fn scan_stmt_exprs(
    st: &IrStmt,
    out: &mut Vec<String>,
    vn: &HashSet<String>,
    line: Option<usize>,
) {
    match st {
        IrStmt::Expr(e)
        | IrStmt::Die { expr: e, .. }
        | IrStmt::Warn { expr: e, .. }
        | IrStmt::SetChildError(e) => scan_expr(e, out, vn, line),
        IrStmt::Output { value, .. } => scan_expr(value, out, vn, line),
        IrStmt::Assign { expr, .. } => scan_expr(expr, out, vn, line),
        IrStmt::Declare { init: Some(e), .. } => scan_expr(e, out, vn, line),
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                scan_expr(e, out, vn, line);
            }
        }
        IrStmt::If { cond, .. } => scan_expr(cond, out, vn, line),
        IrStmt::While { cond, .. } => scan_expr(cond, out, vn, line),
        IrStmt::DoWhile { cond, .. } => scan_expr(cond, out, vn, line),
        IrStmt::Case { discriminant, .. } => scan_expr(discriminant, out, vn, line),
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) => scan_expr(e, out, vn, line),
        IrStmt::Exec { cmd, args, .. } => {
            if let IrExpr::Str(c, _) = cmd {
                let words: Vec<String> = args.iter().filter_map(static_word).collect();
                if let Some(desc) = argument_write(c, &words) {
                    push_once(
                        out,
                        line,
                        format!(
                            "write to {DEVICE} from {desc}: only printf '%s'/'%b' > {DEVICE} is lowered to a frame"
                        ),
                    );
                }
            }
            scan_expr(cmd, out, vn, line);
            for a in args {
                scan_expr(a, out, vn, line);
            }
        }
        _ => {}
    }
}

fn unlifted_stmt(
    st: &IrStmt,
    out: &mut Vec<String>,
    vn: &HashSet<String>,
    line: Option<usize>,
) {
    scan_stmt_exprs(st, out, vn, line);
    match st {
        IrStmt::Redirect { inner, redirects } => {
            for r in redirects {
                if is_device(&r.target) && r.mode != "r" {
                    if let Some(name) = printf_payload(inner)
                        .and_then(|(_, payload)| printf_v_payload(&payload, vn))
                    {
                        out.push(format!(
                            "{}{}",
                            line_tag(line),
                            printf_v_message(&name, &r.mode)
                        ));
                        continue;
                    }
                    // A constant echo/printf fold in the A1 ingress no
                    // longer rewrites a DEVICE redirect: it keeps the
                    // statement (and with it the parser's source line).
                    // The shape that fold WOULD have produced is named
                    // here in the SAME sentence, so one pinned wording
                    // carries the line for both spellings.
                    // The ingress folds `printf '%s' "$var" > f` to
                    // `Redirect { inner: [Output], .. }`, so the printf-v
                    // indirection is read off the Output's value — the same
                    // check the folded `WriteFile` arm makes. Without this
                    // the folded spelling would lose the specific reason.
                    if let [IrStmt::Output { value, .. }] = inner.as_slice() {
                        if let Some(name) = printf_v_payload(value, vn) {
                            out.push(format!(
                                "{}{}",
                                line_tag(line),
                                printf_v_message(&name, &r.mode)
                            ));
                            continue;
                        }
                        out.push(format!(
                            "{}write to {DEVICE} of a computed text value (a folded echo/printf): \
                             only printf '%s'/'%b' > {DEVICE} is lowered to a frame",
                            line_tag(line)
                        ));
                        continue;
                    }
                    out.push(format!(
                        "{}write to {DEVICE} from `{}` (mode '{}'): only printf '%s'/'%b' > {DEVICE} is lowered to a frame",
                        line_tag(line), producer(inner), r.mode
                    ));
                }
            }
            // The redirect's inner commands ARE the same shell statement
            // (`tee /dev/fb0 < in` is one statement), so they inherit its
            // line; a control-flow BODY (below) does not.
            for st in inner {
                unlifted_stmt(st, out, vn, line);
            }
        }
        IrStmt::WriteFile { path, content, .. } if is_device(path) => {
            if let Some(name) = printf_v_payload(content, vn) {
                out.push(format!("{}{}", line_tag(line), printf_v_message(&name, "w")));
            } else {
                out.push(format!(
                    "{}write to {DEVICE} of a computed text value (a folded echo/printf): \
                     only printf '%s'/'%b' > {DEVICE} is lowered to a frame",
                    line_tag(line)
                ));
            }
        }
        IrStmt::Block(b)
        | IrStmt::Function { body: b, .. }
        | IrStmt::While { body: b, .. }
        | IrStmt::For { body: b, .. }
        | IrStmt::ForInit { body: b, .. }
        | IrStmt::DoWhile { body: b, .. }
        | IrStmt::Subshell(b)
        | IrStmt::Background(b) => {
            for st in b.iter() {
                unlifted_stmt(st, out, vn, None);
            }
        }
        IrStmt::If { then, elsifs, else_, .. } => {
            for st in then.iter() {
                unlifted_stmt(st, out, vn, None);
            }
            for (_, b) in elsifs.iter() {
                for st in b.iter() {
                    unlifted_stmt(st, out, vn, None);
                }
            }
            for st in else_.iter() {
                unlifted_stmt(st, out, vn, None);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages.iter() {
                for st in stage.iter() {
                    unlifted_stmt(st, out, vn, None);
                }
            }
        }
        _ => {}
    }
}

fn lift_vec(stmts: &mut Vec<IrStmt>, vn: &HashSet<String>) -> bool {
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= lift_stmt(st, vn);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrExpr, IrStmt, StrStyle};

    fn s(t: &str) -> IrExpr {
        IrExpr::Str(t.to_string(), StrStyle::DoubleQuoted)
    }

    fn var(name: &str) -> IrExpr {
        IrExpr::Var(name.to_string(), None)
    }

    /// `printf <items...> > <path>` as the IR spells it.
    fn printf_redirect(items: Vec<IrExpr>, path: &str) -> IrStmt {
        IrStmt::Redirect {
            inner: vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".into(),
                args: vec![s("printf"), IrExpr::Array(items)],
            })],
            redirects: vec![crate::ir::IrRedirect {
                fd: Some(1),
                mode: "w".into(),
                target: s(path),
                interpolate: false,
            }],
        }
    }

    fn call_of(st: &IrStmt) -> Option<(String, IrExpr)> {
        let IrStmt::Expr(IrExpr::Call { func, args }) = st else {
            return None;
        };
        if func != "exec" {
            return None;
        }
        let [IrExpr::Str(cmd, _), IrExpr::Array(items)] = args.as_slice() else {
            return None;
        };
        if items.len() != 1 {
            return None;
        }
        Some((cmd.clone(), items[0].clone()))
    }

    #[test]
    fn lifts_printf_s_to_fb_frame() {
        let mut stmts = vec![printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0")];
        assert!(transform(&mut stmts), "the frame write should be lifted");
        let (cmd, payload) = call_of(&stmts[0]).expect("statement should be a call");
        assert_eq!(cmd, "fb_frame");
        assert_eq!(payload, var("frame"));
    }

    #[test]
    fn lifts_printf_b_to_the_decoding_entry() {
        let mut stmts = vec![printf_redirect(vec![s("%b"), var("frame")], "/dev/fb0")];
        assert!(transform(&mut stmts));
        let (cmd, payload) = call_of(&stmts[0]).unwrap();
        assert_eq!(cmd, "fb_frame_b");
        assert_eq!(payload, var("frame"));
    }

    #[test]
    fn a_literal_format_is_its_own_bytes() {
        let mut stmts = vec![printf_redirect(vec![s("abcd")], "/dev/fb0")];
        assert!(transform(&mut stmts));
        let (cmd, payload) = call_of(&stmts[0]).unwrap();
        assert_eq!(cmd, "fb_frame");
        assert_eq!(payload, s("abcd"));
    }

    #[test]
    fn a_format_with_a_conversion_is_refused() {
        // `printf "$x"` with a `%s` inside x would consume an argument that
        // is not there: the bytes are not the payload.
        let mut stmts = vec![printf_redirect(vec![s("%s")], "/dev/fb0")];
        assert!(!transform(&mut stmts), "a bare conversion is not a frame");
        assert!(matches!(stmts[0], IrStmt::Redirect { .. }));
    }

    #[test]
    fn echo_is_refused_because_it_appends_a_newline() {
        let st = IrStmt::Redirect {
            inner: vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".into(),
                args: vec![s("echo"), IrExpr::Array(vec![var("frame")])],
            })],
            redirects: vec![crate::ir::IrRedirect {
                fd: Some(1),
                mode: "w".into(),
                target: s("/dev/fb0"),
                interpolate: false,
            }],
        };
        let mut stmts = vec![st];
        assert!(!transform(&mut stmts));
        assert!(matches!(stmts[0], IrStmt::Redirect { .. }));
    }

    #[test]
    fn the_verb_spelling_is_not_a_device_write_any_more() {
        // `/dev/fb0/blocks` is ENOTDIR on real hardware and the compiler no
        // longer pretends otherwise: it stays a file write.
        let mut stmts = vec![printf_redirect(vec![s("%s"), var("p")], "/dev/fb0/blocks")];
        assert!(!transform(&mut stmts));
        assert!(matches!(stmts[0], IrStmt::Redirect { .. }));
    }

    #[test]
    fn an_append_is_a_stream_not_a_frame() {
        let mut st = printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0");
        if let IrStmt::Redirect { redirects, .. } = &mut st {
            redirects[0].mode = "a".into();
        }
        let mut stmts = vec![st];
        assert!(!transform(&mut stmts));
        assert!(matches!(stmts[0], IrStmt::Redirect { .. }));
    }

    #[test]
    fn an_interpolated_target_is_refused() {
        let mut st = printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0");
        if let IrStmt::Redirect { redirects, .. } = &mut st {
            redirects[0].target = IrExpr::Interpolate(vec![
                InterpPart::Lit("$".into()),
                InterpPart::Expr(Box::new(var("DEV"))),
            ]);
        }
        let mut stmts = vec![st];
        assert!(!transform(&mut stmts));
    }

    #[test]
    fn a_writefile_node_is_the_bytes_as_they_are() {
        let mut stmts = vec![IrStmt::WriteFile {
            path: s("/dev/fb0"),
            content: var("frame"),
            append: false,
        }];
        assert!(transform(&mut stmts));
        let (cmd, payload) = call_of(&stmts[0]).unwrap();
        assert_eq!(cmd, "fb_frame");
        assert_eq!(payload, var("frame"));
    }

    #[test]
    fn a_frame_write_inside_a_function_is_lifted() {
        let mut stmts = vec![IrStmt::Function {
            name: "show".into(),
            params: vec![],
            body: vec![printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0")],
            named_blocks: vec![],
        }];
        assert!(transform(&mut stmts));
        let IrStmt::Function { body, .. } = &stmts[0] else {
            panic!("the function must remain a function");
        };
        assert_eq!(call_of(&body[0]).map(|(c, _)| c), Some("fb_frame".to_string()));
    }

    /// `cat <args...>` as the IR spells it.
    fn cat(items: Vec<IrExpr>) -> Vec<IrStmt> {
        vec![IrStmt::Expr(IrExpr::Call {
            func: "exec".into(),
            args: vec![s("cat"), IrExpr::Array(items)],
        })]
    }

    #[test]
    fn a_bare_cat_of_the_node_writes_the_frame_out() {
        let mut stmts = cat(vec![s("/dev/fb0")]);
        assert!(transform(&mut stmts));
        let (cmd, payload) = call_of(&stmts[0]).unwrap();
        assert_eq!(cmd, "fb_capture");
        assert_eq!(payload, s("/dev/stdout"));
    }

    #[test]
    fn a_redirected_cat_of_the_node_captures_the_pixels() {
        let mut stmts = vec![IrStmt::Redirect {
            inner: cat(vec![s("/dev/fb0")]),
            redirects: vec![crate::ir::IrRedirect {
                fd: Some(1),
                mode: "w".into(),
                target: s("/tmp/shot.bin"),
                interpolate: false,
            }],
        }];
        assert!(transform(&mut stmts));
        let (cmd, payload) = call_of(&stmts[0]).unwrap();
        assert_eq!(cmd, "fb_capture");
        assert_eq!(payload, s("/tmp/shot.bin"));
    }

    #[test]
    fn a_capture_of_the_node_is_the_geometry() {
        let mut e = IrExpr::Capture {
            expr: Box::new(IrExpr::Arrow(cat(vec![s("/dev/fb0")]))),
            native: false,
        };
        assert!(lift_expr(&mut e));
        let IrExpr::Capture { expr, .. } = e else { panic!("capture"); };
        let IrExpr::Arrow(stmts) = *expr else { panic!("arrow"); };
        let IrStmt::Expr(IrExpr::Call { func, args }) = &stmts[0] else {
            panic!("the capture body must be a call");
        };
        assert_eq!(func, "exec");
        assert_eq!(args[0], s("fb_geom"));
    }

    #[test]
    fn a_capture_of_cat_FILE_is_not_the_device() {
        let mut e = IrExpr::Capture {
            expr: Box::new(IrExpr::Arrow(cat(vec![s("/tmp/sub.bin")]))),
            native: false,
        };
        assert!(!lift_expr(&mut e));
    }

    #[test]
    fn an_unlifted_write_is_named_by_the_diagnostic() {
        let mut stmts = vec![IrStmt::Redirect {
            inner: vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".into(),
                args: vec![s("echo"), IrExpr::Array(vec![var("frame")])],
            })],
            redirects: vec![crate::ir::IrRedirect {
                fd: Some(1),
                mode: "w".into(),
                target: s("/dev/fb0"),
                interpolate: false,
            }],
        }];
        assert!(unlifted_writes(&stmts, &[], None)[0].contains("`echo`"));
        // …and after the pass the liftable forms are gone, so the detector
        // is about what is LEFT, not about device writes in general.
        let mut lifted = vec![printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0")];
        assert!(transform(&mut lifted));
        assert!(unlifted_writes(&lifted, &[], None).is_empty());
    }

    /// The refusal names WHERE in the shell source the write is, from the
    /// parser's top-level `stmt_lines` markup — and names the ABSENCE when
    /// there is no entry (a synthesized statement), rather than guessing.
    #[test]
    fn an_unlifted_write_names_the_shell_source_line() {
        let stmts = vec![IrStmt::Redirect {
            inner: cat(vec![s("payload.bin")]),
            redirects: vec![crate::ir::IrRedirect {
                fd: Some(1),
                mode: "w".into(),
                target: s("/dev/fb0"),
                interpolate: false,
            }],
        }];
        let named = unlifted_writes(&stmts, &[(0, 7)], None);
        assert!(named[0].starts_with("line 7: "), "{named:?}");
        // No recorded line: the sentence says so; it never quietly omits
        // the tag or reuses an index that no longer names this statement.
        let unnamed = unlifted_writes(&stmts, &[], None);
        assert!(unnamed[0].starts_with("line unknown: "), "{unnamed:?}");
        // With the source file the line is a location: `file:line:`. The
        // absence of a line stays named rather than being papered over with
        // the file name, which would make it look located.
        // A path is reduced to its basename: the line is a location a
        // person can open, not a temp directory the harness happened to use.
        let sourced = unlifted_writes(&stmts, &[(0, 7)], Some("/tmp/build/prog.sh"));
        assert!(sourced[0].starts_with("prog.sh:7: "), "{sourced:?}");
        let sourced_unknown = unlifted_writes(&stmts, &[], Some("prog.sh"));
        assert!(
            sourced_unknown[0].starts_with("prog.sh:line unknown: "),
            "{sourced_unknown:?}"
        );
    }

    /// `printf -v frame '%b' …` DECODES bytes into a variable; a frame
    /// written from that variable is a run-time value the compiler cannot
    /// see (and a decoded NUL cannot survive a C string), so the write is
    /// refused instead of lifted or compiled to a file write.
    #[test]
    fn a_printf_v_variable_is_not_a_frame_payload() {
        let mut stmts = vec![
            IrStmt::Expr(IrExpr::Call {
                func: "builtin".into(),
                args: vec![
                    s("printf"),
                    IrExpr::Array(vec![s("-v"), s("frame"), s("%b"), s("\\x41\\x42")]),
                ],
            }),
            printf_redirect(vec![s("%s"), crate::ir::IrExpr::Var("frame".into(), None)], "/dev/fb0"),
        ];
        assert!(!transform(&mut stmts), "the decoded frame must not be lifted");
        assert!(
            matches!(&stmts[1], IrStmt::Redirect { .. }),
            "the write is left standing for the refusal to name"
        );
        let d = unlifted_writes(&stmts, &[], None);
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("`printf -v`"), "{}", d[0]);
        assert!(d[0].contains("${frame}"), "{}", d[0]);

        // A variable that is NOT a printf -v target stays a frame payload:
        // the shell string holds bytes, and the device paints exactly those.
        let mut plain = vec![printf_redirect(
            vec![s("%s"), crate::ir::IrExpr::Var("row".into(), None)],
            "/dev/fb0",
        )];
        assert!(transform(&mut plain));
        assert!(unlifted_writes(&plain, &[], None).is_empty());
    }

    #[test]
    fn gated_to_the_c_target() {
        use crate::transforms::{set_target, transform_applies};
        set_target(Some("c"));
        assert!(transform_applies("fbdev-frame"));
        set_target(Some("perl"));
        assert!(!transform_applies("fbdev-frame"));
        set_target(None);
        set_target(None);
    }

    /// …and on a target where the pass cannot run, the write is exactly what
    /// `apply` reports: nothing lowers it, so no backend may compile it to a
    /// `fopen` that fails at run time.
    #[test]
    fn a_non_c_target_leaves_the_write_for_the_refusal() {
        use crate::transforms::{apply, set_target};
        let mut stmts = vec![printf_redirect(vec![s("%s"), var("frame")], "/dev/fb0")];
        set_target(Some("perl"));
        apply(&mut stmts);
        assert!(matches!(&stmts[0], IrStmt::Redirect { .. }));
        assert_eq!(unlifted_writes(&stmts, &[], None).len(), 1);
        set_target(None);
    }
}
