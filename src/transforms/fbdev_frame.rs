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
//! framebuffer, so the verb channel could only ever be a compiler-private
//! fiction. It is gone: a write to the node carries the FRAME, and the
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
//!   payload is not a plain word `fb_call_opt` renders in-process.
//!
//! ## Gating
//!
//! Only the C backend renders `fb_*` calls in-process. Gated in
//! `transform_applies` to the explicit `c` target (the `fbdev-gpu-hexrun`
//! precedent); every other backend keeps the file write, which is correct
//! everywhere the node is a real file.

use crate::ir::{InterpPart, IrExpr, IrStmt};

/// The device node. A closed set of one: `/dev/webgl` was the pre-port
/// spelling of the verb channel, not a framebuffer, and it is not replaced.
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

/// Is this expression exactly the device node, with no expansion?
fn is_device(e: &IrExpr) -> bool {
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
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= lift_stmt(st);
    }
    changed
}

fn lift_stmt(st: &mut IrStmt) -> bool {
    match st {
        // `printf ... > /dev/fb0` — fd 1, write mode, exactly one redirect.
        IrStmt::Redirect { inner, redirects } => {
            let changed = lift_vec(inner);
            if redirects.len() == 1 {
                let r = &redirects[0];
                let is_frame_write = r.mode == "w"
                    && r.fd.map(|fd| fd == 1).unwrap_or(true)
                    && is_device(&r.target);
                if is_frame_write {
                    if let Some((primitive, payload)) = printf_payload(inner) {
                        if payload_direct_ok(&payload) {
                            *st = frame_call(primitive, payload);
                            return true;
                        }
                    }
                }
            }
            changed
        }
        // `WriteFile { path: "/dev/fb0", content }` — the non-redirect form.
        // The content is the bytes, so no decoding is involved.
        IrStmt::WriteFile { path, content, append } => {
            if *append || !is_device(path) || !payload_direct_ok(content) {
                return false;
            }
            let payload = content.clone();
            *st = frame_call("fb_frame", payload);
            true
        }
        // Recurse into every composite body: a frame write nested in an
        // `if`, a loop or a function is still the same write.
        IrStmt::Block(b)
        | IrStmt::Function { body: b, .. }
        | IrStmt::While { body: b, .. }
        | IrStmt::For { body: b, .. }
        | IrStmt::ForInit { body: b, .. }
        | IrStmt::DoWhile { body: b, .. } => lift_vec(b),
        IrStmt::Subshell(b) | IrStmt::Background(b) => lift_vec(b),
        IrStmt::If { then: b, elsifs, else_, .. } => {
            let mut changed = lift_vec(b);
            for (_, eb) in elsifs.iter_mut() {
                changed |= lift_vec(eb);
            }
            changed |= lift_vec(else_);
            changed
        }
        IrStmt::Pipeline { stages, .. } => {
            let mut changed = false;
            for stage in stages.iter_mut() {
                changed |= lift_vec(stage);
            }
            changed
        }
        _ => false,
    }
}

fn lift_vec(stmts: &mut Vec<IrStmt>) -> bool {
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= lift_stmt(st);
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
}
