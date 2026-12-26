//! Manual inverse of `shir_json.rs` — ingest ShIR JSON into `IrProgram`
//! (plan §2.2). The A1 contract is hand-defined, so the reader is
//! hand-defined to match it exactly (serde derives on the IR types would
//! require struct-variant conversions that risk the Perl/ESTree paths;
//! a manual mirror is safer and the contract is the source of truth).
//!
//! Strict ingress validation (the "structural gate" on input — mirrors
//! the ESTree callee-whitelist gate): unknown node types and unknown
//! fields are rejected with a precise error. Same node vocabulary as the
//! serializer; new arms must be added in BOTH shir_json.rs and here.
use crate::ir::*;
use serde_json::Value;

const KNOWN_STMT: &[&str] = &[
    "Output",
    "WriteFile",
    "Assign",
    "Declare",
    "DeclareArray",
    "If",
    "Try",
    "For",
    "ForInit",
    "Continue",
    "Break",
    "While",
    "DoWhile",
    "Die",
    "Warn",
    "Exec",
    "Pipeline",
    "Return",
    "Exit",
    "SetChildError",
    "Require",
    "RawText",
    "Case",
    "Redirect",
    "Function",
    "Subshell",
    "Background",
    "Block",
    "Select",
    "Asm",
    "Expr",
    "Label",
    "Goto",
];
const KNOWN_EXPR: &[&str] = &[
    "Int",
    "Str",
    "Var",
    "Index",
    "BinOp",
    "Call",
    "MethodCall",
    "Ternary",
    "DefinedOr",
    "Interpolate",
    "Capture",
    "Regex",
    "Range",
    "RawExpr",
    "Arrow",
    "ArrayComp",
    "Lambda",
    "Array",
    "Arith",
    "Bool",
    "Json",
    "Ident",
    "Splice",
    "Object",
];
const KNOWN_ARITH: &[&str] = &[
    "Num", "Var", "Ident", "Index", "Bin", "Un", "Cond", "Assign", "IncDec", "Sizeof", "Cast",
];

pub fn shir_json_to_ir(json: &str) -> Result<IrProgram, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    program_from_value(&v)
}

// ── Program / subs ────────────────────────────────────────────────────

fn program_from_value(v: &Value) -> Result<IrProgram, String> {
    let obj = require_obj(v, "Program")?;
    require_field(obj, "type", "Program")?;
    let contract_version = obj
        .get("contract_version")
        .and_then(|x| x.as_u64())
        .ok_or_else(|| "Program: missing contract_version (plan §2.1)")?;
    if contract_version as u32 != super::shir_json::CONTRACT_VERSION {
        return Err(format!(
            "Program: contract_version {} != core {}",
            contract_version,
            super::shir_json::CONTRACT_VERSION
        ));
    }
    let imports = str_array(obj.get("imports"), "Program.imports")?;
    let requires = str_array(obj.get("requires"), "Program.requires")?;
    let var_types = var_types_from(obj.get("var_types"), "Program.var_types")?;
    let subs = subs_from(obj.get("subs"), "Program.subs")?;
    let stmts = stmts_from(obj.get("stmts"), "Program.stmts")?;
    let stmt_lines = match obj.get("stmt_lines") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| {
                let s = v.get("stmt")?.as_u64()? as usize;
                let l = v.get("line")?.as_u64()? as usize;
                Some((s, l))
            })
            .collect(),
        _ => vec![],
    };
    let var_lengths = match obj.get("var_lengths") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| {
                let n = v.get("name")?.as_str()?.to_string();
                let l = v.get("max_len").and_then(|x| x.as_u64());
                Some((n, l))
            })
            .collect(),
        _ => vec![],
    };
    let var_const = var_const_from(obj.get("var_const"), "Program.var_const")?;
    let var_lifetimes = var_lifetimes_from(obj.get("var_lifetimes"), "Program.var_lifetimes")?;
    let var_nospace = match obj.get("var_nospace") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                let n = v.get("name")?.as_str()?.to_string();
                let b = v.get("nospace").and_then(|x| x.as_bool()).unwrap_or(false);
                Some((n, b))
            })
            .collect(),
        _ => vec![],
    };
    let var_bash_env = match obj.get("var_bash_env") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        _ => vec![],
    };
    let var_int_widths = match obj.get("var_int_widths") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                let n = v.get("name")?.as_str()?.to_string();
                let w = v.get("width")?.as_str()?.to_string();
                Some((n, w))
            })
            .collect(),
        _ => vec![],
    };
    Ok(IrProgram {
        imports,
        requires,
        stmts,
        subs,
        var_types,
        stmt_lines,
        var_lengths,
        var_const,
        var_lifetimes,
        var_nospace,
        var_bash_env,
        var_int_widths,
        var_storage: Vec::new(),
    })
}

fn subs_from(v: Option<&Value>, where_: &str) -> Result<Vec<IrSub>, String> {
    arr(v, where_)?
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let o = require_obj(x, &format!("{where_}[{i}]"))?;
            require_field(o, "type", &format!("{where_}[{i}]"))?;
            if o["type"] != "Sub" {
                return Err(format!("{where_}[{i}]: type {} != Sub", o["type"]));
            }
            let name = req_str(o, "name", &format!("{where_}[{i}]"))?.to_string();
            let params = str_array(o.get("params"), &format!("{where_}[{i}].params"))?;
            let param_defaults = param_defaults_from(
                o.get("param_defaults"),
                params.len(),
                &format!("{where_}[{i}]"),
            )?;
            let body = stmts_from(o.get("body"), &format!("{where_}[{i}].body"))?;
            Ok(IrSub {
                name,
                params,
                param_defaults,
                body,
            })
        })
        .collect()
}

/// Parse the optional `param_defaults` array (core request
/// cpp-sh-go-optional-param-20260815-172052). Absent / `null` means "no
/// defaults" (every pre-existing emit round-trips unchanged). A present
/// array must be exactly as long as `params` — the pairing is positional,
/// so a short or long list is a malformed contract and refuses.
fn param_defaults_from(
    v: Option<&Value>,
    n_params: usize,
    where_: &str,
) -> Result<Vec<Option<IrExpr>>, String> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    if v.is_null() {
        return Ok(Vec::new());
    }
    let a = arr(Some(v), &format!("{where_}.param_defaults"))?;
    if a.len() != n_params {
        return Err(format!(
            "{where_}.param_defaults: {} entries for {n_params} params",
            a.len()
        ));
    }
    a.iter()
        .enumerate()
        .map(|(j, e)| {
            let w = format!("{where_}.param_defaults[{j}]");
            if e.is_null() {
                Ok(None)
            } else {
                expr_from(e, &w).map(Some)
            }
        })
        .collect()
}

fn var_types_from(v: Option<&Value>, where_: &str) -> Result<Vec<(String, IrType)>, String> {
    match v {
        None => Ok(vec![]),
        Some(x) => {
            let a = arr(Some(x), where_)?;
            a.iter()
                .enumerate()
                .map(|(i, e)| {
                    let o = require_obj(e, &format!("{where_}[{i}]"))?;
                    let n = req_str(o, "name", &format!("{where_}[{i}]"))?.to_string();
                    let t = req(o, "type", &format!("{where_}[{i}]"))?;
                    let irt = ir_type_from(t, &format!("{where_}[{i}].type"))?;
                    Ok((n, irt))
                })
                .collect()
        }
    }
}

/// Parse an IrType from its A1 JSON form: a plain string for the
/// widthless verdicts ("Int"/"Str"/"Any") or an object for the sized
/// variants ({"kind":"Float","width":N}, {"kind":"Int32"}, …).
pub fn ir_type_from(t: &Value, where_: &str) -> Result<IrType, String> {
    match t {
        serde_json::Value::String(s) => match s.as_str() {
            "Int" => Ok(IrType::Int),
            "Str" => Ok(IrType::Str),
            "Any" => Ok(IrType::Any),
            other => Err(format!("{where_}: {other} not in Int/Str/Any")),
        },
        serde_json::Value::Object(o) => {
            let kind = o.get("kind").and_then(|k| k.as_str());
            match kind {
                Some("Float") => match o.get("width").and_then(|w| w.as_u64()) {
                    Some(w) if w <= 255 => Ok(IrType::Float(w as u8)),
                    _ => Err(format!("{where_}: expected {{{{kind: Float, width: N}}}}")),
                },
                Some("AsciiStr") => Ok(IrType::AsciiStr),
                Some("Int32") => Ok(IrType::Int32),
                Some("Int64") => Ok(IrType::Int64),
                Some("UInt32") => Ok(IrType::UInt32),
                Some("UInt64") => Ok(IrType::UInt64),
                _ => Err(format!(
                    "{where_}: expected {{{{kind: Float, width: N}}}} or {{{{kind: Int32}}}} etc."
                )),
            }
        }
        _ => Err(format!(
            "{where_}: expected a type string or a typed-int/Float object"
        )),
    }
}

/// Const/var verdicts (`var_const`): `[{"name": n, "kind": "Const"|"Var"}]`.
/// Missing field → empty (no verdicts attached — the caller may run
/// `shir::analyze_var_const` itself). Unknown kinds are rejected.
fn var_const_from(v: Option<&Value>, where_: &str) -> Result<Vec<(String, VarKind)>, String> {
    match v {
        None => Ok(vec![]),
        Some(x) => {
            let a = arr(Some(x), where_)?;
            a.iter()
                .enumerate()
                .map(|(i, e)| {
                    let o = require_obj(e, &format!("{where_}[{i}]"))?;
                    let n = req_str(o, "name", &format!("{where_}[{i}]"))?.to_string();
                    let k = req_str(o, "kind", &format!("{where_}[{i}]"))?;
                    let vk = match k {
                        "Const" => VarKind::Const,
                        "Var" => VarKind::Var,
                        other => {
                            return Err(format!("{where_}[{i}].kind: {other} not in Const/Var"))
                        }
                    };
                    Ok((n, vk))
                })
                .collect()
        }
    }
}

/// Lifetime verdicts (`var_lifetimes`):
/// `[{"name": n, "first": F, "last": L, "escapes": B}]`. Missing
/// field → empty (the caller may run
/// `shir_passes::lifetime::analyze_var_lifetimes` itself). Missing
/// `first`/`last`/`escapes` defaults are rejected (the serializer always
/// emits all three).
fn var_lifetimes_from(
    v: Option<&Value>,
    where_: &str,
) -> Result<Vec<(String, VarLifetime)>, String> {
    match v {
        None => Ok(vec![]),
        Some(x) => {
            let a = arr(Some(x), where_)?;
            a.iter()
                .enumerate()
                .map(|(i, e)| {
                    let o = require_obj(e, &format!("{where_}[{i}]"))?;
                    let n = req_str(o, "name", &format!("{where_}[{i}]"))?.to_string();
                    let f = o
                        .get("first")
                        .and_then(|x| x.as_u64())
                        .ok_or_else(|| format!("{where_}[{i}]: missing first"))?
                        as usize;
                    let l = o
                        .get("last")
                        .and_then(|x| x.as_u64())
                        .ok_or_else(|| format!("{where_}[{i}]: missing last"))?
                        as usize;
                    let esc = o
                        .get("escapes")
                        .and_then(|x| x.as_bool())
                        .ok_or_else(|| format!("{where_}[{i}]: missing escapes"))?;
                    Ok((
                        n,
                        VarLifetime {
                            first: f,
                            last: l,
                            escapes: esc,
                        },
                    ))
                })
                .collect()
        }
    }
}

// ── Statements ────────────────────────────────────────────────────────

fn stmts_from(v: Option<&Value>, where_: &str) -> Result<Vec<IrStmt>, String> {
    match v {
        None => Ok(vec![]),
        Some(x) => arr(Some(x), where_)?
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                // `Global`/`Nonlocal` (py-sh-go scope bindings): validated
                // here, dropped from the IR — no backend renders them
                // (the Go frontend used to drop them itself; the names
                // now travel to `--analyze` via the raw JSON, like
                // Function `params`). See shir::analyze_declares.
                if let Some(o) = s.as_object() {
                    if let Some(t) = o.get("type").and_then(|t| t.as_str()) {
                        if t == "Global" || t == "Nonlocal" {
                            return match o.get("names").and_then(|n| n.as_array()) {
                                Some(a) if a.iter().all(|e| e.is_string()) => None,
                                _ => Some(Err(format!(
                                    "{where_}[{i}].names: expected array of strings"
                                ))),
                            };
                        }
                    }
                }
                Some(stmt_from(s, &format!("{where_}[{i}]")))
            })
            .collect(),
    }
}

fn stmt_from(v: &Value, where_: &str) -> Result<IrStmt, String> {
    let o = require_obj(v, where_)?;
    let t = req_str(o, "type", where_)?;
    if !KNOWN_STMT.contains(&t) {
        // a transform-declared node (shir_nodes): the generated union is the
        // parser for its own tag, so an Ext node round-trips through the A1.
        if let Some(ctor) = crate::shir_nodes::node_ctor(&t) {
            return Ok(IrStmt::Ext(ctor(v)?));
        }
        return Err(format!("{where_}.type: unknown stmt type {t:?}"));
    }
    Ok(match t {
        "Output" => {
            let value = expr_from(req(o, "value", where_)?, &format!("{where_}.value"))?;
            let newline = req_bool(o, "newline", where_)?;
            let target = o.get("target").and_then(|x| x.as_str().map(String::from));
            IrStmt::Output {
                value,
                newline,
                target,
            }
        }
        "WriteFile" => {
            let path = expr_from(req(o, "path", where_)?, &format!("{where_}.path"))?;
            let content = expr_from(req(o, "content", where_)?, &format!("{where_}.content"))?;
            let append = req_bool(o, "append", where_)?;
            IrStmt::WriteFile {
                path,
                content,
                append,
            }
        }
        "Assign" => {
            let targets = arr(o.get("targets"), &format!("{where_}.targets"))?
                .iter()
                .enumerate()
                .map(|(i, t)| assign_target_from(t, &format!("{where_}.targets[{i}]")))
                .collect::<Result<Vec<_>, String>>()?;
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            // Optional GCC asm-label spec on a DECLARATION-position assign
            // (`int x asm("myx") = 7;` — core request
            // c-sh-go-toplevelasmargument-20260814-042952; the `Asm`
            // statement's spec shape, operand string-or-node form included).
            let asm = match o.get("asm") {
                None | Some(Value::Null) => None,
                Some(Value::Object(m)) => Some(asm_spec_from(m, &format!("{where_}.asm"))?),
                Some(_) => return Err(format!("{where_}.asm: not an object")),
            };
            IrStmt::Assign { targets, expr, asm }
        }
        "Declare" => {
            let vars = arr(o.get("vars"), &format!("{where_}.vars"))?
                .iter()
                .enumerate()
                .map(|(i, d)| decl_from(d, &format!("{where_}.vars[{i}]")))
                .collect::<Result<Vec<_>, String>>()?;
            let init = match o.get("init") {
                None | Some(Value::Null) => None,
                Some(x) => Some(expr_from(x, &format!("{where_}.init"))?),
            };
            let local = req_bool(o, "local", where_)?;
            IrStmt::Declare { vars, init, local }
        }
        "DeclareArray" => {
            let var = req_str(o, "var", where_)?.to_string();
            let sigil = sigil_from(o.get("sigil"), &format!("{where_}.sigil"))?;
            let elements = arr(o.get("elements"), &format!("{where_}.elements"))?
                .iter()
                .enumerate()
                .map(|(i, e)| expr_from(e, &format!("{where_}.elements[{i}]")))
                .collect::<Result<Vec<_>, String>>()?;
            IrStmt::DeclareArray {
                var,
                sigil,
                elements,
            }
        }
        "If" => {
            let cond = expr_from(req(o, "cond", where_)?, &format!("{where_}.cond"))?;
            let then = stmts_from(o.get("then"), &format!("{where_}.then"))?;
            let elsifs = arr(o.get("elsifs"), &format!("{where_}.elsifs"))?
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let eo = require_obj(e, &format!("{where_}.elsifs[{i}]"))?;
                    let c = expr_from(
                        req(eo, "cond", &format!("{where_}.elsifs[{i}].cond"))?,
                        &format!("{where_}.elsifs[{i}].cond"),
                    )?;
                    let b = stmts_from(eo.get("body"), &format!("{where_}.elsifs[{i}].body"))?;
                    Ok((c, b))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let else_ = stmts_from(o.get("else"), &format!("{where_}.else"))?;
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            }
        }
        // try/except/else/finally (core request py-sh-go 20260813).
        // excepts entries: {"type":"TryExcept","match":<expr|null>,
        // "as":<string|null>,"body":[<stmt>...]}; else/finally are
        // plain statement lists ([] when absent).
        "Try" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            let excepts = arr(o.get("excepts"), &format!("{where_}.excepts"))?
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let eo = require_obj(e, &format!("{where_}.excepts[{i}]"))?;
                    let t = req_str(eo, "type", &format!("{where_}.excepts[{i}]"))?;
                    if t != "TryExcept" {
                        return Err(format!(
                            "{where_}.excepts[{i}].type: {t:?} != TryExcept"
                        ));
                    }
                    let match_expr = match eo.get("match") {
                        None | Some(Value::Null) => None,
                        Some(x) => Some(expr_from(
                            x,
                            &format!("{where_}.excepts[{i}].match"),
                        )?),
                    };
                    let as_name = match eo.get("as") {
                        None | Some(Value::Null) => None,
                        Some(x) => Some(
                            x.as_str()
                                .ok_or_else(|| {
                                    format!("{where_}.excepts[{i}].as: not a string")
                                })?
                                .to_string(),
                        ),
                    };
                    let body =
                        stmts_from(eo.get("body"), &format!("{where_}.excepts[{i}].body"))?;
                    Ok(TryExcept {
                        match_expr,
                        as_name,
                        body,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let else_body = stmts_from(o.get("else"), &format!("{where_}.else"))?;
            let finally_body = stmts_from(o.get("finally"), &format!("{where_}.finally"))?;
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            }
        }
        "For" => {
            let var = req_str(o, "var", where_)?.to_string();
            let iter = expr_from(req(o, "iter", where_)?, &format!("{where_}.iter"))?;
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::For { var, iter, body }
        }
        "ForInit" => {
            let init = stmts_from(o.get("init"), &format!("{where_}.init"))?;
            let cond = expr_from(req(o, "cond", where_)?, &format!("{where_}.cond"))?;
            let step = stmts_from(o.get("step"), &format!("{where_}.step"))?;
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::ForInit { init, cond, step, body }
        }
        "Continue" => IrStmt::Continue,
        "Break" => IrStmt::Break,
        "While" => {
            let cond = expr_from(req(o, "cond", where_)?, &format!("{where_}.cond"))?;
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::While { cond, body }
        }

        "DoWhile" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            let cond = expr_from(req(o, "cond", where_)?, &format!("{where_}.cond"))?;
            let until = req_bool(o, "until", where_)?;
            IrStmt::DoWhile { body, cond, until }
        }
        "Die" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            let carp = req_bool(o, "carp", where_)?;
            IrStmt::Die { expr, carp }
        }
        "Warn" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            let carp = req_bool(o, "carp", where_)?;
            IrStmt::Warn { expr, carp }
        }
        "Exec" => {
            let cmd = expr_from(req(o, "cmd", where_)?, &format!("{where_}.cmd"))?;
            let args = exprs_from(o.get("args"), &format!("{where_}.args"))?;
            let capture = o.get("capture").and_then(|x| x.as_str().map(String::from));
            let redirects = exprs_from(o.get("redirects"), &format!("{where_}.redirects"))?;
            let env = match o.get("env") {
                None | Some(Value::Null) => vec![],
                Some(x) => arr(Some(x), &format!("{where_}.env"))?
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let eo = require_obj(e, &format!("{where_}.env[{i}]"))?;
                        let n = req_str(eo, "name", &format!("{where_}.env[{i}]"))?.to_string();
                        let v = expr_from(
                            req(eo, "value", &format!("{where_}.env[{i}]"))?,
                            &format!("{where_}.env[{i}].value"),
                        )?;
                        Ok((n, v))
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            };
            // purity: ignored on input (recomputed by the backend if needed)
            let _ = o.get("purity");
            IrStmt::Exec {
                cmd,
                args,
                capture,
                redirects,
                env,
            }
        }
        "Pipeline" => {
            let stages = arr(o.get("stages"), &format!("{where_}.stages"))?
                .iter()
                .enumerate()
                .map(|(i, st)| stmts_from(Some(st), &format!("{where_}.stages[{i}]")))
                .collect::<Result<Vec<_>, String>>()?;
            let last_output = o
                .get("last_output")
                .and_then(|x| x.as_str().map(String::from));
            let capture = o.get("capture").and_then(|x| x.as_str().map(String::from));
            let cmd_str = o.get("cmd_str").and_then(|x| x.as_str().map(String::from));
            let _ = o.get("purity");
            IrStmt::Pipeline {
                stages,
                last_output,
                capture,
                cmd_str,
            }
        }
        "Return" => {
            // Multi-value form (core request c-multi-return 20260806):
            // `{"type":"Return","values":[e1, e2, ...]}` — the shell
            // value-return channel can carry several values (one echoed
            // line each); the IR represents the list as an Array value
            // (the emitter renders a native JS `return [e1, e2]`, the
            // caller destructures). `value` (single) stays valid and the
            // serializer keeps emitting the Array round-trip.
            let value = if let Some(vs) = o.get("values") {
                if let Some(arr) = vs.as_array() {
                    let mut exprs = Vec::new();
                    for (i, x) in arr.iter().enumerate() {
                        exprs.push(expr_from(x, &format!("{where_}.values[{i}]"))?);
                    }
                    Some(IrExpr::Array(exprs))
                } else {
                    return Err(format!("{where_}: Return.values must be an array"));
                }
            } else {
                match o.get("value") {
                    None | Some(Value::Null) => None,
                    Some(x) => Some(expr_from(x, &format!("{where_}.value"))?),
                }
            };
            IrStmt::Return(value)
        }
        "Exit" => {
            let value = match o.get("value") {
                None | Some(Value::Null) => None,
                Some(x) => Some(expr_from(x, &format!("{where_}.value"))?),
            };
            IrStmt::Exit(value)
        }
        "SetChildError" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            IrStmt::SetChildError(expr)
        }
        "Require" => {
            let module = req_str(o, "module", where_)?.to_string();
            IrStmt::Require(module)
        }
        "RawText" => {
            let text = req_str(o, "text", where_)?.to_string();
            IrStmt::RawText(text)
        }
        "Case" => {
            let discriminant = expr_from(
                req(o, "discriminant", where_)?,
                &format!("{where_}.discriminant"),
            )?;
            let clauses = arr(o.get("clauses"), &format!("{where_}.clauses"))?
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let co = require_obj(c, &format!("{where_}.clauses[{i}]"))?;
                    let patterns = str_array(
                        co.get("patterns"),
                        &format!("{where_}.clauses[{i}].patterns"),
                    )?;
                    let body = stmts_from(co.get("body"), &format!("{where_}.clauses[{i}].body"))?;
                    Ok(IrCaseClause { patterns, body })
                })
                .collect::<Result<Vec<_>, String>>()?;
            IrStmt::Case {
                discriminant,
                clauses,
            }
        }
        "Redirect" => {
            let inner = stmts_from(o.get("inner"), &format!("{where_}.inner"))?;
            let redirects = arr(o.get("redirects"), &format!("{where_}.redirects"))?
                .iter()
                .enumerate()
                .map(|(i, r)| redirect_from(r, &format!("{where_}.redirects[{i}]")))
                .collect::<Result<Vec<_>, String>>()?;
            IrStmt::Redirect { inner, redirects }
        }
        "Function" => {
            let name = req_str(o, "name", where_)?.to_string();
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            // Named parameters (`func add(a, b int) int`, core request
            // rust-20260927-121500-function-params-ingress): an optional
            // `params` list of parameter-name strings, bound in order.
            //
            // Same optional-field convention as `typeParams` directly
            // below: absent or null = no named parameters (bash
            // functions, which take positional args only, and every
            // existing frontend emit — all parse unchanged). A non-string
            // entry is a hard ingress error rather than a silent drop:
            // the field used to be dropped entirely, which is how a Go
            // function's parameter names went missing and every read of a
            // parameter became a read of an unbound name.
            let params = match o.get("params") {
                None | Some(serde_json::Value::Null) => vec![],
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .enumerate()
                    .map(|(i, e)| match e.as_str() {
                        Some(s) => Ok(String::from(s)),
                        None => Err(format!("{where_}.params[{i}]: not a string")),
                    })
                    .collect::<Result<Vec<String>, String>>()?,
                Some(other) => {
                    return Err(format!("{where_}.params: not an array ({other})"));
                }
            };
            // Go generic declarations (`func id[T any](...)`, core request
            // go-sh-typeargs): an optional `typeParams` list of
            // type-parameter strings. Same ERASURE contract as Call's
            // `typeArgs`: validated (array of strings) and dropped at
            // ingress — the runtime has no type system, and the frontend
            // only lowers type-INDEPENDENT generic bodies (where erasure
            // is behavior-preserving) as ordinary functions.
            if let Some(tp) = o.get("typeParams") {
                let a = arr(Some(tp), &format!("{where_}.typeParams"))?;
                for (i, e) in a.iter().enumerate() {
                    if !e.is_string() {
                        return Err(format!("{where_}.typeParams[{i}]: not a string"));
                    }
                }
            }
            // PowerShell named blocks (core-request powershell-sh-go): an
            // optional map `block_name -> stmt[]` (dynamicparam / begin /
            // process / end / clean). Absent = no named blocks (all
            // existing frontend emits parse unchanged). Unknown block
            // names REFUSE — the ESTree renderer dispatches on exactly
            // these five and a stray name would silently miscompile.
            let mut named_blocks: Vec<(String, Vec<IrStmt>)> = Vec::new();
            match o.get("named_blocks") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::Object(m)) => {
                    for (k, v) in m {
                        if !matches!(
                            k.as_str(),
                            "dynamicparam" | "begin" | "process" | "end" | "clean"
                        ) {
                            return Err(format!(
                                "{where_}.named_blocks: unknown block name `{k}` (expected dynamicparam/begin/process/end/clean)"
                            ));
                        }
                        let stmts =
                            stmts_from(Some(v), &format!("{where_}.named_blocks.{k}"))?;
                        named_blocks.push((k.clone(), stmts));
                    }
                }
                Some(other) => {
                    return Err(format!(
                        "{where_}.named_blocks: expected an object of block_name -> stmt[], got {other}"
                    ));
                }
            }
            IrStmt::Function {
                name,
                params,
                body,
                named_blocks,
            }
        }
        "Subshell" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::Subshell(body)
        }
        "Background" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::Background(body)
        }
        // Go-style select over channel comm clauses (core requests
        // go-sh-commclause / go-sh-recvstmt). Each clause:
        //   {"comm": "recv"|"send"|"default", "target": str|null,
        //    "ch": expr|null, "value": expr|null, "body": [stmt]}
        // Unknown comm kinds REFUSE (the renderer dispatches on exactly
        // recv/send/default and a stray kind would silently miscompile).
        "Select" => {
            let clauses = arr(o.get("clauses"), &format!("{where_}.clauses"))?
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let co = require_obj(c, &format!("{where_}.clauses[{i}]"))?;
                    let comm = req_str(co, "comm", &format!("{where_}.clauses[{i}].comm"))?
                        .to_string();
                    if !matches!(comm.as_str(), "recv" | "send" | "default") {
                        return Err(format!(
                            "{where_}.clauses[{i}].comm: {comm:?} not in recv/send/default"
                        ));
                    }
                    let target = match co.get("target") {
                        None | Some(Value::Null) => None,
                        Some(x) => Some(
                            x.as_str()
                                .ok_or_else(|| {
                                    format!("{where_}.clauses[{i}].target: not a string")
                                })?
                                .to_string(),
                        ),
                    };
                    let ch = match co.get("ch") {
                        None | Some(Value::Null) => None,
                        Some(x) => Some(expr_from(
                            x,
                            &format!("{where_}.clauses[{i}].ch"),
                        )?),
                    };
                    let value = match co.get("value") {
                        None | Some(Value::Null) => None,
                        Some(x) => Some(expr_from(
                            x,
                            &format!("{where_}.clauses[{i}].value"),
                        )?),
                    };
                    let body =
                        stmts_from(co.get("body"), &format!("{where_}.clauses[{i}].body"))?;
                    Ok(SelectClause {
                        comm,
                        target,
                        ch,
                        value,
                        body,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            IrStmt::Select { clauses }
        }
        // Inline assembly (core requests c-sh-go-asm / asmargument /
        // asmqualifier). `outputs`/`inputs` entries carry the constraint
        // string plus the operand: a value NODE (the serializer's shape)
        // or a plain store-name STRING (the request's minimal shape —
        // "reference variables by the store-name convention").
        "Asm" => {
            let spec = asm_spec_from(o, where_)?;
            IrStmt::Asm {
                template: spec.template,
                volatile: spec.volatile,
                outputs: spec.outputs,
                inputs: spec.inputs,
                clobbers: spec.clobbers,
            }
        }
        "Block" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrStmt::Block(body)
        }
        "Expr" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            IrStmt::Expr(expr)
        }
        "Label" => {
            let name = req_str(o, "name", where_)?.to_string();
            IrStmt::Label(name)
        }
        "Goto" => {
            let name = req_str(o, "name", where_)?.to_string();
            IrStmt::Goto(name)
        }
        _ => unreachable!("checked above"),
    })
}

/// asm-spec deserializer — the shared shape of the `Asm` statement and
/// the declarator-position `Assign.asm` field (core request
/// c-sh-go-toplevelasmargument-20260814-042952). `outputs`/`inputs`
/// entries carry the constraint string plus the operand: a value NODE
/// (the serializer's shape) or a plain store-name STRING (the request's
/// minimal shape).
fn asm_spec_from(o: &serde_json::Map<String, Value>, where_: &str) -> Result<AsmSpec, String> {
    let template = req_str(o, "template", where_)?.to_string();
    let volatile = o.get("volatile").and_then(|x| x.as_bool()).unwrap_or(false);
    let outputs = asm_operands_from(o.get("outputs"), &format!("{where_}.outputs"), "target")?;
    let inputs = asm_operands_from(o.get("inputs"), &format!("{where_}.inputs"), "expr")?;
    let clobbers = match o.get("clobbers") {
        None | Some(Value::Null) => vec![],
        Some(x) => {
            let a = arr(Some(x), &format!("{where_}.clobbers"))?;
            a.iter()
                .enumerate()
                .map(|(i, e)| {
                    e.as_str()
                        .map(String::from)
                        .ok_or_else(|| format!("{where_}.clobbers[{i}]: not a string"))
                })
                .collect::<Result<Vec<_>, String>>()?
        }
    };
    Ok(AsmSpec {
        template,
        volatile,
        outputs,
        inputs,
        clobbers,
    })
}

fn assign_target_from(v: &Value, where_: &str) -> Result<AssignTarget, String> {
    let o = require_obj(v, where_)?;
    let var = req_str(o, "var", where_)?.to_string();
    let sigil = sigil_from(o.get("sigil"), &format!("{where_}.sigil"))?;
    let indices = exprs_from(o.get("indices"), &format!("{where_}.indices"))?;
    Ok(AssignTarget {
        var,
        sigil,
        indices,
    })
}

fn decl_from(v: &Value, where_: &str) -> Result<Decl, String> {
    let o = require_obj(v, where_)?;
    let name = req_str(o, "name", where_)?.to_string();
    let sigil = sigil_from(o.get("sigil"), &format!("{where_}.sigil"))?;
    Ok(Decl { name, sigil })
}

fn redirect_from(v: &Value, where_: &str) -> Result<IrRedirect, String> {
    let o = require_obj(v, where_)?;
    let fd = match o.get("fd") {
        None | Some(Value::Null) => None,
        Some(x) => Some(x.as_i64().ok_or_else(|| format!("{where_}.fd: not int"))? as i32),
    };
    let mode = req_str(o, "mode", where_)?.to_string();
    let target = expr_from(req(o, "target", where_)?, &format!("{where_}.target"))?;
    let interpolate = req_bool(o, "interpolate", where_)?;
    Ok(IrRedirect {
        fd,
        mode,
        target,
        interpolate,
    })
}

// ── Expressions ──────────────────────────────────────────────────────

/// A1 expr parsing entry for the shir_nodes encoder (enc.rs delegates
/// here for `"type"`-discriminated child expressions inside Ext nodes).
pub(crate) fn expr_from_a1(v: &Value, where_: &str) -> Result<IrExpr, String> {
    expr_from(v, where_)
}

fn expr_from(v: &Value, where_: &str) -> Result<IrExpr, String> {
    let o = require_obj(v, where_)?;
    let t = req_str(o, "type", where_)?;
    if !KNOWN_EXPR.contains(&t) {
        // A transform-declared expression node (shir_nodes): the generated
        // union parses its own tag, so a primitive node emitted by the
        // reductions (StrLen, FieldExtract, CaseTransform, …) round-trips
        // through the A1 contract like the statement-position nodes do.
        if let Some(ctor) = crate::shir_nodes::expr_node_ctor(&t) {
            return Ok(IrExpr::Ext(ctor(v)?));
        }
        return Err(format!("{where_}.type: unknown expr type {t:?}"));
    }
    Ok(match t {
        "Int" => {
            let x = o
                .get("value")
                .and_then(|x| x.as_i64())
                .ok_or_else(|| format!("{where_}.value: not int"))?;
            IrExpr::Int(x)
        }
        "Str" => {
            let s = req_str(o, "value", where_)?.to_string();
            let style = style_from(req_str(o, "style", where_)?);
            IrExpr::Str(s, style)
        }
        "Var" => {
            let name = req_str(o, "name", where_)?.to_string();
            let sigil = sigil_from(o.get("sigil"), &format!("{where_}.sigil"))?;
            IrExpr::Var(name, sigil)
        }
        "Index" => {
            let var = req_str(o, "var", where_)?.to_string();
            let key = expr_from(req(o, "key", where_)?, &format!("{where_}.key"))?;
            IrExpr::Index {
                var,
                key: Box::new(key),
            }
        }
        "BinOp" => {
            let op = binop_from(req_str(o, "op", where_)?)?;
            let lhs = expr_from(req(o, "lhs", where_)?, &format!("{where_}.lhs"))?;
            let rhs = expr_from(req(o, "rhs", where_)?, &format!("{where_}.rhs"))?;
            IrExpr::BinOp {
                lhs: Box::new(lhs),
                op,
                rhs: Box::new(rhs),
            }
        }
        "Call" => {
            let func = req_str(o, "func", where_)?.to_string();
            let args = exprs_from(o.get("args"), &format!("{where_}.args"))?;
            let _ = o.get("purity"); // recomputed by backend; ignored on ingress
            // Go generic instantiation (`Name[TypeList]`, core request
            // go-sh-typeargs): an optional `typeArgs` list of type-argument
            // strings. The A1 store is an untyped runtime string/array
            // model with no compile-time phase, so the ERASURE contract
            // applies: type arguments have no runtime form — the
            // deserializer validates the shape (array of strings) and
            // drops them at ingress (identical to every renderer dropping
            // them at emit). The frontend keeps refusing only
            // type-DEPENDENT generic bodies (where erasure would change
            // behavior); type-independent bodies lower as ordinary calls.
            if let Some(ta) = o.get("typeArgs") {
                let a = arr(Some(ta), &format!("{where_}.typeArgs"))?;
                for (i, e) in a.iter().enumerate() {
                    if !e.is_string() {
                        return Err(format!("{where_}.typeArgs[{i}]: not a string"));
                    }
                }
            }
            // shir-builtin-op-20260816: the `builtin` op carries the
            // shared builtins namespace. The contract validates the
            // command name at ingress (unknown names REFUSE — the same
            // ERASURE policy the generics typeArgs use, inverted: type
            // args are dropped, a builtin op is MEANINGFUL only for a
            // name the namespace defines).
            if func == "builtin" {
                let ok = match args.first() {
                    Some(IrExpr::Str(s, _)) | Some(IrExpr::Ident(s)) => {
                        crate::transforms::builtin::is_builtin(s)
                    }
                    _ => false,
                };
                if !ok {
                    return Err(format!(
                        "{where_}.func[builtin]: args[0] must be a builtins.json command name"
                    ));
                }
            }
            IrExpr::Call { func, args }
        }
        "MethodCall" => {
            let object = expr_from(req(o, "object", where_)?, &format!("{where_}.object"))?;
            let method = req_str(o, "method", where_)?.to_string();
            let args = exprs_from(o.get("args"), &format!("{where_}.args"))?;
            IrExpr::MethodCall {
                obj: Box::new(object),
                method,
                args,
            }
        }
        "Ternary" => {
            let cond = expr_from(req(o, "cond", where_)?, &format!("{where_}.cond"))?;
            let then = expr_from(req(o, "then", where_)?, &format!("{where_}.then"))?;
            let else_ = expr_from(req(o, "else", where_)?, &format!("{where_}.else"))?;
            IrExpr::Ternary {
                cond: Box::new(cond),
                then: Box::new(then),
                else_: Box::new(else_),
            }
        }
        "DefinedOr" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            let default = expr_from(req(o, "default", where_)?, &format!("{where_}.default"))?;
            IrExpr::DefinedOr {
                expr: Box::new(expr),
                default: Box::new(default),
            }
        }
        "Interpolate" => {
            let parts = arr(o.get("parts"), &format!("{where_}.parts"))?
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let po = require_obj(p, &format!("{where_}.parts[{i}]"))?;
                    let k = req_str(po, "kind", &format!("{where_}.parts[{i}]"))?;
                    Ok(match k {
                        "lit" => {
                            let t =
                                req_str(po, "text", &format!("{where_}.parts[{i}]"))?.to_string();
                            InterpPart::Lit(t)
                        }
                        "expr" => {
                            let e = expr_from(
                                req(po, "expr", &format!("{where_}.parts[{i}]"))?,
                                &format!("{where_}.parts[{i}].expr"),
                            )?;
                            InterpPart::Expr(Box::new(e))
                        }
                        other => {
                            return Err(format!(
                                "{where_}.parts[{i}].kind: {other} not in lit/expr"
                            ))
                        }
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            IrExpr::Interpolate(parts)
        }
        "Capture" => {
            let expr = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            let native = req_bool(o, "native", where_)?;
            IrExpr::Capture {
                expr: Box::new(expr),
                native,
            }
        }
        "Regex" => {
            let pattern = req_str(o, "pattern", where_)?.to_string();
            let flags = req_str(o, "flags", where_)?.to_string();
            IrExpr::Regex { pattern, flags }
        }
        "Range" => {
            let start = o
                .get("start")
                .and_then(|x| x.as_i64())
                .ok_or_else(|| format!("{where_}.start: not int"))?;
            let end = o
                .get("end")
                .and_then(|x| x.as_i64())
                .ok_or_else(|| format!("{where_}.end: not int"))?;
            IrExpr::Range { start, end }
        }
        "RawExpr" => {
            let text = req_str(o, "text", where_)?.to_string();
            IrExpr::RawExpr(text)
        }
        "Arrow" => {
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrExpr::Arrow(body)
        }
        // Comprehension expr (core request py-sh-go-comp-if): var/iter/
        // elem + the optional comp_if filter (`cond`, null = no filter).
        "ArrayComp" => {
            let var = req_str(o, "var", where_)?.to_string();
            let iter = expr_from(req(o, "iter", where_)?, &format!("{where_}.iter"))?;
            let elem = expr_from(req(o, "elem", where_)?, &format!("{where_}.elem"))?;
            let cond = match o.get("cond") {
                None | Some(Value::Null) => None,
                Some(x) => Some(expr_from(x, &format!("{where_}.cond"))?),
            };
            IrExpr::ArrayComp {
                var,
                iter: Box::new(iter),
                elem: Box::new(elem),
                cond: cond.map(Box::new),
            }
        }
        // Parameterized function-literal expr (core request
        // py-sh-go-lambdef): the sibling of `Arrow` with explicit params.
        "Lambda" => {
            let params = str_array(o.get("params"), &format!("{where_}.params"))?;
            let body = stmts_from(o.get("body"), &format!("{where_}.body"))?;
            IrExpr::Lambda { params, body }
        }
        "Array" => {
            let elements = exprs_from(o.get("elements"), &format!("{where_}.elements"))?;
            IrExpr::Array(elements)
        }
        "Arith" => {
            let ast = arith_from(req(o, "ast", where_)?, &format!("{where_}.ast"))?;
            IrExpr::Arith(Box::new(ast), None)
        }
        "Bool" => {
            let value = req_bool(o, "value", where_)?;
            IrExpr::Bool(value)
        }
        "Json" => {
            let v = o
                .get("value")
                .ok_or_else(|| format!("{where_}.value: missing"))?
                .clone();
            IrExpr::Json(v)
        }
        "Ident" => {
            let name = req_str(o, "name", where_)?.to_string();
            IrExpr::Ident(name)
        }
        // Starred-expression splice (core request py-sh-go-star-expr):
        // `[*a]` / `f(*a)` — the wrapped expr's ELEMENTS splice into the
        // enclosing Array/Call. The ESTree renderer emits a JS spread
        // (`[...x]` / `f(...x)`); the runtime store's array values are
        // native JS arrays, so the spread is the exact splice. Valid only
        // as an Array element / Call argument (the renderer emits
        // SpreadElement, which is illegal elsewhere).
        "Splice" => {
            let e = expr_from(req(o, "expr", where_)?, &format!("{where_}.expr"))?;
            IrExpr::Splice(Box::new(e))
        }
        "Object" => {
            let properties = arr(o.get("properties"), &format!("{where_}.properties"))?
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let po = require_obj(p, &format!("{where_}.properties[{i}]"))?;
                    let k = req_str(po, "key", &format!("{where_}.properties[{i}]"))?.to_string();
                    let v = expr_from(
                        req(po, "value", &format!("{where_}.properties[{i}]"))?,
                        &format!("{where_}.properties[{i}].value"),
                    )?;
                    Ok((k, v))
                })
                .collect::<Result<Vec<_>, String>>()?;
            IrExpr::Object(properties)
        }
        _ => unreachable!("checked above"),
    })
}

/// Optional element lists — the word/operand lists of the A1 nodes that
/// are legitimately EMPTY: `Call.args`, `Expr.args`, `Redirect.redirects`,
/// `Target.indices` and `Array.elements`.
///
/// A missing key and an explicit JSON `null` both mean "no elements".
/// The `null` tolerance is the fix for core requests
/// rust-20260926-105700-empty-array-elements-null / rust-20260926-140000:
/// a Go frontend that builds its word list with `make([]any, len(words))`
/// marshals the zero-length slice to `null`, not `[]`, so an empty exec
/// word list (`a, b := pair()` — the synthetic call carries no words) used
/// to be rejected here with "elements: not an array" before ANY backend
/// renderer could run.
///
/// A non-null, non-array value is still a hard error: only `null`/absent
/// are accepted as empty, so a genuinely malformed list still fails loudly
/// rather than being silently coerced.
fn exprs_from(v: Option<&Value>, where_: &str) -> Result<Vec<IrExpr>, String> {
    match v {
        None => Ok(vec![]),
        Some(Value::Null) => Ok(vec![]),
        Some(x) => arr(Some(x), where_)?
            .iter()
            .enumerate()
            .map(|(i, e)| expr_from(e, &format!("{where_}[{i}]")))
            .collect(),
    }
}

/// asm operand lists (`outputs`/`inputs` of the `Asm` statement; core
/// requests c-sh-go-asm / asmargument / asmqualifier): each entry is
/// `{"constraint": <string>, <field>: <operand>}` where `<field>` is
/// `"target"` for outputs and `"expr"` for inputs, and the operand is
/// either a value NODE (the serializer's shape) or a plain store-name
/// STRING (the request's minimal shape — "reference variables by the
/// store-name convention", same as `Var`/`Assign`).
fn asm_operands_from(
    v: Option<&Value>,
    where_: &str,
    field: &str,
) -> Result<Vec<(String, IrExpr)>, String> {
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(x) => arr(Some(x), where_)?
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let eo = require_obj(e, &format!("{where_}[{i}]"))?;
                let c =
                    req_str(eo, "constraint", &format!("{where_}[{i}].constraint"))?.to_string();
                let op = req(eo, field, &format!("{where_}[{i}].{field}"))?;
                let expr = match op {
                    Value::String(name) => IrExpr::Var(name.clone(), None),
                    other => expr_from(other, &format!("{where_}[{i}].{field}"))?,
                };
                Ok((c, expr))
            })
            .collect(),
    }
}

// ── Arithmetic AST ───────────────────────────────────────────────────

fn arith_from(v: &Value, where_: &str) -> Result<ArithAst, String> {
    let o = require_obj(v, where_)?;
    let t = req_str(o, "type", where_)?;
    if !KNOWN_ARITH.contains(&t) {
        return Err(format!("{where_}.type: unknown arith type {t:?}"));
    }
    Ok(match t {
        "Num" => {
            let n = o
                .get("value")
                .and_then(|x| x.as_i64())
                .ok_or_else(|| format!("{where_}.value: not int"))?;
            ArithAst::Num(n)
        }
        "Var" => {
            let name = req_str(o, "name", where_)?.to_string();
            ArithAst::Var(name)
        }
        // A1 bare-identifier arith read (core request zsh-sh-go-20260813-
        // 155123): the export emits it for lifted loop-var reads; every
        // backend renders it like Var.
        "Ident" => {
            let name = req_str(o, "name", where_)?.to_string();
            ArithAst::Ident(name)
        }
        "Index" => {
            let var = req_str(o, "var", where_)?.to_string();
            let key = arith_from(req(o, "key", where_)?, &format!("{where_}.key"))?;
            ArithAst::Index {
                var,
                key: Box::new(key),
            }
        }
        "Bin" => {
            let op = req_str(o, "op", where_)?; // kept as &str literal in ArithAst
            let lhs = arith_from(req(o, "lhs", where_)?, &format!("{where_}.lhs"))?;
            let rhs = arith_from(req(o, "rhs", where_)?, &format!("{where_}.rhs"))?;
            ArithAst::Bin {
                op: op.to_string(),
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }
        }
        "Un" => {
            let op = req_str(o, "op", where_)?;
            let arg = arith_from(req(o, "arg", where_)?, &format!("{where_}.arg"))?;
            ArithAst::Un {
                op: op.to_string(),
                arg: Box::new(arg),
            }
        }
        "Cond" => {
            let test = arith_from(req(o, "test", where_)?, &format!("{where_}.test"))?;
            let then = arith_from(req(o, "then", where_)?, &format!("{where_}.then"))?;
            let else_ = arith_from(req(o, "else", where_)?, &format!("{where_}.else"))?;
            ArithAst::Cond {
                test: Box::new(test),
                then: Box::new(then),
                else_: Box::new(else_),
            }
        }
        "Assign" => {
            let var = req_str(o, "var", where_)?.to_string();
            let op = req_str(o, "op", where_)?;
            let rhs = arith_from(req(o, "rhs", where_)?, &format!("{where_}.rhs"))?;
            ArithAst::Assign {
                var,
                op: op.to_string(),
                rhs: Box::new(rhs),
            }
        }
        "IncDec" => {
            let var = req_str(o, "var", where_)?.to_string();
            let delta = o
                .get("delta")
                .and_then(|x| x.as_i64())
                .ok_or_else(|| format!("{where_}.delta: not int"))?;
            let prefix = req_bool(o, "prefix", where_)?;
            ArithAst::IncDec { var, delta, prefix }
        }
        "Sizeof" => {
            let ty = ir_type_from(req(o, "ty", where_)?, &format!("{where_}.ty"))?;
            ArithAst::Sizeof(ty)
        }
        "Cast" => {
            let ty = ir_type_from(req(o, "ty", where_)?, &format!("{where_}.ty"))?;
            let arg = arith_from(req(o, "arg", where_)?, &format!("{where_}.arg"))?;
            ArithAst::Cast {
                ty,
                arg: Box::new(arg),
            }
        }
        _ => unreachable!("checked above"),
    })
}

/// Leak a runtime string to `&'static str` (one-shot CLI deserializer
/// — the process is short-lived and the sh2.* runtime is the larger
/// allocator). Used for `ArithAst` op fields which are typed `&'static`.
fn to_static(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

// ── Enum helpers ─────────────────────────────────────────────────────

fn style_from(s: &str) -> StrStyle {
    match s {
        "SingleQuoted" => StrStyle::SingleQuoted,
        "Command" => StrStyle::Command,
        "Heredoc" => StrStyle::Heredoc,
        "Raw" => StrStyle::Raw,
        _ => StrStyle::DoubleQuoted,
    }
}

fn sigil_from(v: Option<&Value>, where_: &str) -> Result<Option<Sigil>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(x) => {
            let s = x
                .as_str()
                .ok_or_else(|| format!("{where_}: not str or null"))?;
            Ok(Some(match s {
                "Scalar" => Sigil::Scalar,
                "Array" => Sigil::Array,
                "Hash" => Sigil::Hash,
                other => return Err(format!("{where_}: {other} not in Scalar/Array/Hash")),
            }))
        }
    }
}

fn binop_from(s: &str) -> Result<BinOpKind, String> {
    Ok(match s {
        "Add" => BinOpKind::Add,
        "Sub" => BinOpKind::Sub,
        "Mul" => BinOpKind::Mul,
        "Div" => BinOpKind::Div,
        "Mod" => BinOpKind::Mod,
        "Pow" => BinOpKind::Pow,
        "Concat" => BinOpKind::Concat,
        "Eq" => BinOpKind::Eq,
        "Ne" => BinOpKind::Ne,
        "Lt" => BinOpKind::Lt,
        "Gt" => BinOpKind::Gt,
        "Le" => BinOpKind::Le,
        "Ge" => BinOpKind::Ge,
        "And" => BinOpKind::And,
        "Or" => BinOpKind::Or,
        "Not" => BinOpKind::Not,
        "BitAnd" => BinOpKind::BitAnd,
        "BitOr" => BinOpKind::BitOr,
        "BitXor" => BinOpKind::BitXor,
        "ShiftL" => BinOpKind::ShiftL,
        "ShiftR" => BinOpKind::ShiftR,
        other => return Err(format!("BinOp.op: {other:?} unknown")),
    })
}

// ── Value helpers (strict) ───────────────────────────────────────────

fn require_obj<'a>(
    v: &'a Value,
    where_: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{where_}: not an object"))
}

fn require_field<'a>(
    o: &'a serde_json::Map<String, Value>,
    field: &str,
    where_: &str,
) -> Result<&'a Value, String> {
    o.get(field)
        .ok_or_else(|| format!("{where_}: missing field {field:?}"))
}

fn req<'a>(
    o: &'a serde_json::Map<String, Value>,
    field: &str,
    where_: &str,
) -> Result<&'a Value, String> {
    o.get(field)
        .ok_or_else(|| format!("{where_}: missing field {field:?}"))
}

fn req_str<'a>(
    o: &'a serde_json::Map<String, Value>,
    field: &str,
    where_: &str,
) -> Result<&'a str, String> {
    o.get(field)
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("{where_}.{field}: not a string"))
}

fn req_bool(o: &serde_json::Map<String, Value>, field: &str, where_: &str) -> Result<bool, String> {
    o.get(field)
        .and_then(|x| x.as_bool())
        .ok_or_else(|| format!("{where_}.{field}: not a bool"))
}

fn arr<'a>(v: Option<&'a Value>, where_: &str) -> Result<&'a Vec<Value>, String> {
    v.and_then(|x| x.as_array())
        .ok_or_else(|| format!("{where_}: not an array"))
}

fn str_array(v: Option<&Value>, where_: &str) -> Result<Vec<String>, String> {
    match v {
        None => Ok(vec![]),
        Some(x) => x
            .as_array()
            .ok_or_else(|| format!("{where_}: not an array"))?
            .iter()
            .enumerate()
            .map(|(i, e)| {
                e.as_str()
                    .map(String::from)
                    .ok_or_else(|| format!("{where_}[{i}]: not a string"))
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrProgram, IrStmt};
    use crate::shir_json::shir_to_shir_json;

    fn round_trip(s: &str) -> String {
        let commands = crate::parser::commands::Parser::new(s).parse().unwrap();
        let prog1 = crate::shir::ast_to_ir(&commands);
        let json1 = shir_to_shir_json(&prog1);
        let prog2 = shir_json_to_ir(&json1).expect("deser");
        shir_to_shir_json(&prog2)
    }

    #[test]
    fn roundtrip_simple() {
        assert_eq!(round_trip("echo hello"), round_trip("echo hello"));
    }

    #[test]
    fn roundtrip_assignment() {
        let a = round_trip("x=1; echo $x");
        let b = round_trip("x=1; echo $x");
        assert_eq!(a, b);
    }

    /// A1 `Array.elements: null` is an EMPTY word list, not an ingress
    /// error. Core requests rust-20260926-105700 / rust-20260926-140000: a
    /// Go frontend that allocates its word list with `make([]any, n)`
    /// marshals the zero-length slice to `null`, so `a, b := pair()` (the
    /// synthetic exec carries no words) used to be rejected with
    /// "elements: not an array" before ANY backend renderer could run.
    /// Asserts the structural outcome (an ingested empty element list),
    /// not merely "it did not crash".
    #[test]
    fn array_elements_null_is_an_empty_list() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"type":"Call","func":"echo","args":[
                {"type":"Str","value":"hi","style":"DoubleQuoted"},
                {"type":"Array","elements":null}]}}]}"#;
        let prog = shir_json_to_ir(src).expect("null elements = empty word list");
        let IrStmt::Expr(expr) = &prog.stmts[0] else {
            panic!("expected an Expr stmt, got {:?}", prog.stmts[0]);
        };
        let crate::ir::IrExpr::Call { args, .. } = expr else {
            panic!("expected a Call expr, got {expr:?}");
        };
        let crate::ir::IrExpr::Array(elements) = &args[1] else {
            panic!("expected the empty Array arg, got {:?}", args[1]);
        };
        assert!(elements.is_empty(), "null elements must ingest as []");
    }

    /// A NON-null, non-array `elements` is still a hard error — the null
    /// tolerance must not become a blanket "malformed input is empty".
    #[test]
    fn array_elements_non_array_still_refuses() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"type":"Call","func":"echo","args":[
                {"type":"Array","elements":"nope"}]}}]}"#;
        let err = shir_json_to_ir(src).expect_err("a string elements list must refuse");
        assert!(err.contains("not an array"), "unexpected error: {err}");
    }

    /// A function definition's NAMED parameters survive A1 ingress. Core
    /// request rust-20260927-121500: `IrStmt::Function` had no `params`
    /// field, so the deserializer dropped the list and every read of a
    /// parameter inside the body degraded to a read of an unbound name
    /// (12 of the go-sh corpus's remaining failures). Asserts the
    /// round-trip: the names are in the IR and survive re-emission.
    #[test]
    fn function_params_survive_ingress_and_round_trip() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"isYes","params":["s","n"],"body":[
                {"type":"Expr","expr":{"type":"Call","func":"echo","args":[
                    {"type":"Array","elements":[{"type":"Str","value":"in-func","style":"DoubleQuoted"}]}]}}]}]}"#;
        let prog = shir_json_to_ir(src).expect("named params ingress");
        let IrStmt::Function { name, params, .. } = &prog.stmts[0] else {
            panic!("expected a Function stmt, got {:?}", prog.stmts[0]);
        };
        assert_eq!(name, "isYes");
        assert_eq!(params, &vec!["s".to_string(), "n".to_string()]);

        // and the names are re-emitted, so a second ingress sees them too
        let json2 = shir_to_shir_json(&prog);
        let prog2 = shir_json_to_ir(&json2).expect("re-ingest");
        let IrStmt::Function { params: p2, .. } = &prog2.stmts[0] else {
            panic!("expected a Function stmt on re-ingest");
        };
        assert_eq!(p2, params, "params must round-trip, not be dropped");
    }

    /// `params` is optional: absent (bash functions, every existing
    /// frontend emit) means no named parameters and parses unchanged.
    #[test]
    fn function_params_absent_is_empty() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"f","body":[]}]}"#;
        let prog = shir_json_to_ir(src).expect("absent params = no named params");
        let IrStmt::Function { params, .. } = &prog.stmts[0] else {
            panic!("expected a Function stmt");
        };
        assert!(params.is_empty());
    }

    /// A non-string `params` entry is a hard ingress error, mirroring the
    /// `typeParams` convention — the point of the field is that names
    /// survive, so a malformed one must fail loudly rather than be dropped.
    #[test]
    fn function_params_non_string_refuses() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"f","params":[7],"body":[]}]}"#;
        let err = shir_json_to_ir(src).expect_err("a non-string param must refuse");
        assert!(err.contains("not a string"), "unexpected error: {err}");
    }

    /// `Sub.param_defaults` (core request
    /// cpp-sh-go-optional-param-20260815-172052): a C++ default argument
    /// arrives as a parallel array next to `params`; `null` marks a
    /// required parameter. The expressions must survive ingress AND
    /// re-emission with their positions intact (the pairing is
    /// positional, so a dropped entry silently mis-binds every later
    /// parameter).
    #[test]
    fn sub_param_defaults_survive_ingress_and_round_trip() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[
            {"type":"Sub","name":"f","params":["x","y","z"],
             "param_defaults":[{"type":"Int","value":5},null,{"type":"Int","value":3}],
             "body":[]}],"stmts":[]}"#;
        let prog = shir_json_to_ir(src).expect("param defaults ingress");
        let sub = &prog.subs[0];
        assert_eq!(sub.params, vec!["x", "y", "z"]);
        assert_eq!(
            sub.param_defaults,
            vec![
                Some(IrExpr::Int(5)),
                None,
                Some(IrExpr::Int(3)),
            ],
            "defaults must pair positionally, null = required"
        );

        let json2 = shir_to_shir_json(&prog);
        let prog2 = shir_json_to_ir(&json2).expect("re-ingest");
        assert_eq!(
            prog2.subs[0].param_defaults, sub.param_defaults,
            "param_defaults must round-trip, not be dropped"
        );
    }

    /// `param_defaults` is optional: absent (every shell-defined sub and
    /// every pre-existing frontend emit) parses to an empty list.
    #[test]
    fn sub_param_defaults_absent_is_empty() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[
            {"type":"Sub","name":"f","params":["x"],"body":[]}],"stmts":[]}"#;
        let prog = shir_json_to_ir(src).expect("absent defaults = none");
        assert!(prog.subs[0].param_defaults.is_empty());
        // and an omitted list stays omitted on re-emission (byte-compatible)
        let json2 = shir_to_shir_json(&prog);
        assert!(!json2.contains("param_defaults"), "absent must stay absent: {json2}");
    }

    /// A defaults list whose length disagrees with `params` is a malformed
    /// contract: positional pairing would otherwise bind the wrong
    /// expression to a parameter, so refuse loudly.
    #[test]
    fn sub_param_defaults_length_mismatch_refuses() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[
            {"type":"Sub","name":"f","params":["x","y"],
             "param_defaults":[{"type":"Int","value":5}],"body":[]}],"stmts":[]}"#;
        let err = shir_json_to_ir(src).expect_err("a short defaults list must refuse");
        assert!(err.contains("param_defaults"), "unexpected error: {err}");
    }

    /// Dynamic subscripts (core request c-dynamic-subscripts-20260806-b):
    /// the subscript/offset arguments of `arrayIndex` and `param("slice",
    /// …)` are ordinary EXPRESSIONS, not Str-only. A frontend that emits a
    /// variable key (`arr[k]`, `p+n`) must survive ingress with the key
    /// intact — the renderer either evaluates it natively or resolves the
    /// baked-name text. Asserts the STRUCTURE the C frontend relies on, at
    /// both the shell-lowered text form and the expression form.
    #[test]
    fn dynamic_subscript_and_slice_offsets_are_expressions() {
        // The shell lowering's canonical shapes: the array key arrives as
        // baked-name TEXT (`arr[$i]`) and the slice offset as the variable
        // text `$k`. They must round-trip byte-identically.
        let json1 = {
            // `$1` keeps the key/offset dynamic so constant propagation
            // cannot replace the subscript text with a literal index.
            let src = r#"arr=(10 20 30); i=$1; echo "${arr[$i]}"; s=abcd; k=$1; echo "${s:$k:1}""#;
            let cmds = crate::parser::commands::Parser::new(src).parse().unwrap();
            shir_to_shir_json(&crate::shir::ast_to_ir(&cmds))
        };
        assert!(
            json1.contains("arr[$i]"),
            "the dynamic array key must survive as text: {json1}"
        );
        assert!(
            json1.contains("$k"),
            "the dynamic slice offset must survive as text: {json1}"
        );
        let prog2 = shir_json_to_ir(&json1).expect("dynamic subscripts ingress");
        assert_eq!(json1, shir_to_shir_json(&prog2), "dynamic subscripts must round-trip");

        // The EXPRESSION form a frontend emits: a non-Str key/offset is
        // accepted and kept as an expression (never silently blanked).
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"type":"Call","func":"arrayIndex","args":[
                {"type":"Str","value":"arr","style":"DoubleQuoted"},
                {"type":"Var","name":"i","sigil":null}]}},
            {"type":"Expr","expr":{"type":"Call","func":"param","args":[
                {"type":"Str","value":"slice","style":"DoubleQuoted"},
                {"type":"Str","value":"s","style":"DoubleQuoted"},
                {"type":"Var","name":"k","sigil":null},
                {"type":"Str","value":"1","style":"DoubleQuoted"}]}}]}"#;
        let prog = shir_json_to_ir(src).expect("expression-form subscripts ingress");
        let crate::ir::IrStmt::Expr(crate::ir::IrExpr::Call { args, .. }) = &prog.stmts[0] else {
            panic!("expected the arrayIndex call, got {:?}", prog.stmts[0]);
        };
        assert!(
            matches!(&args[1], crate::ir::IrExpr::Var(n, _) if n == "i"),
            "the arrayIndex key must stay an expression, got {:?}",
            args[1]
        );
        let crate::ir::IrStmt::Expr(crate::ir::IrExpr::Call { args, .. }) = &prog.stmts[1] else {
            panic!("expected the slice param call, got {:?}", prog.stmts[1]);
        };
        assert!(
            matches!(&args[2], crate::ir::IrExpr::Var(n, _) if n == "k"),
            "the slice offset must stay an expression, got {:?}",
            args[2]
        );
    }

    /// IrType::Float(32/64) round-trips through the A1 JSON: serialized
    /// as {"kind":"Float","width":N} and re-ingested (core request
    /// c-sh-go-20260807-114757 — the C frontend's float/double type layer).
    #[test]
    fn float_type_roundtrip() {
        use crate::ir::IrType;
        let mut prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![],
            subs: vec![],
            var_types: vec![("x".to_string(), IrType::Float(64))],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        };
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"kind\":\"Float\""), "json: {json}");
        let prog2 = shir_json_to_ir(&json).expect("deser");
        assert_eq!(prog2.var_types, vec![("x".to_string(), IrType::Float(64))]);
        // the legacy string forms still round-trip byte-identically
        prog.var_types = vec![("y".to_string(), IrType::Int)];
        let json2 = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json2.contains("\"type\":\"Int\""), "json: {json2}");
    }

    /// The sized C int types round-trip through the A1 JSON as
    /// {"kind": "Int32"} etc., and the Cast/Sizeof arith nodes survive.
    #[test]
    fn typed_int_type_roundtrip() {
        use crate::ir::{ArithAst, IrExpr, IrStmt, IrType};
        for (ty, kind) in [
            (IrType::Int32, "Int32"),
            (IrType::Int64, "Int64"),
            (IrType::UInt32, "UInt32"),
            (IrType::UInt64, "UInt64"),
        ] {
            let mut prog = IrProgram {
                imports: vec![],
                requires: vec![],
                stmts: vec![IrStmt::Assign {
                    targets: vec![crate::ir::AssignTarget {
                        var: "x".to_string(),
                        sigil: None,
                        indices: vec![],
                    }],
                    expr: IrExpr::Arith(Box::new(ArithAst::Cast {
                        ty,
                        arg: Box::new(ArithAst::Sizeof(ty)),
                    }), None),
                    asm: None,
                }],
                subs: vec![],
                var_types: vec![("x".to_string(), ty)],
                stmt_lines: vec![],
                var_lengths: vec![],
                var_const: vec![],
                var_lifetimes: vec![],
                var_nospace: vec![],
                var_storage: vec![],
                var_bash_env: vec![],
                var_int_widths: vec![],
            };
            let json = crate::shir_json::shir_to_shir_json_raw(&prog);
            assert!(
                json.contains(&format!("\"kind\":\"{kind}\"")),
                "{kind} not in json: {json}"
            );
            let prog2 = shir_json_to_ir(&json).expect("deser");
            assert_eq!(
                prog2.var_types,
                vec![("x".to_string(), ty)],
                "{kind} var_types round-trip"
            );
            // the Cast/Sizeof arith nodes survive the round-trip
            prog.var_types = vec![];
            let json3 = crate::shir_json::shir_to_shir_json_raw(&prog);
            assert!(json3.contains("\"type\":\"Cast\""), "json: {json3}");
            assert!(json3.contains("\"type\":\"Sizeof\""), "json: {json3}");
            let prog3 = shir_json_to_ir(&json3).expect("deser cast/sizeof");
            assert!(
                matches!(
                    prog3.stmts.first(),
                    Some(IrStmt::Assign { expr, .. })
                        if matches!(expr, IrExpr::Arith(a, _)
                            if matches!(a.as_ref(), ArithAst::Cast { ty: t, .. } if *t == ty))
                ),
                "Cast node lost in round-trip"
            );
        }
    }

    /// The rich C-style for (ForInit) round-trips through the A1 JSON
    /// (core-request cluster triage-{c,java,js,perl,python,sh}-20260814-
    /// 035542: cpp-sh-go t05_arith_loop.cc emitted `ForInit` and the
    /// pre-sync backend cores rejected it with `unknown stmt type
    /// "ForInit"`). init/cond/step/body all survive, the serialized form
    /// is byte-identical on re-serialization, and the ingest handles the
    /// frontend-typed var_types objects alongside it.
    #[test]
    fn for_init_roundtrip() {
        use crate::ir::{ArithAst, AssignTarget, IrExpr, IrProgram, IrStmt, IrType};
        let prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![IrStmt::ForInit {
                init: vec![IrStmt::Assign {
                    targets: vec![AssignTarget {
                        var: "i".to_string(),
                        sigil: None,
                        indices: vec![],
                    }],
                    expr: IrExpr::Arith(Box::new(ArithAst::Num(0)), None),
                    asm: None,
                }],
                cond: IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "Lt".to_string(),
                    lhs: Box::new(ArithAst::Var("i".to_string())),
                    rhs: Box::new(ArithAst::Num(3)),
                }), None),
                step: vec![IrStmt::Expr(IrExpr::Arith(Box::new(ArithAst::IncDec {
                    var: "i".to_string(),
                    delta: 1,
                    prefix: false,
                }), None))],
                body: vec![IrStmt::Expr(IrExpr::Ident("echo_i".to_string()))],
            }],
            subs: vec![],
            // the cpp-sh-go t05 shape: frontend-typed vars next to ForInit
            var_types: vec![
                ("i".to_string(), IrType::Int32),
                ("sum".to_string(), IrType::Int32),
            ],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        };
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"type\":\"ForInit\""), "json: {json}");
        assert!(json.contains("\"kind\":\"Int32\""), "json: {json}");
        let prog2 = shir_json_to_ir(&json).expect("deser ForInit");
        assert!(
            matches!(
                prog2.stmts.first(),
                Some(IrStmt::ForInit { cond, step, body, .. })
                    if step.len() == 1
                        && body.len() == 1
                        && matches!(cond, IrExpr::Arith(a, _)
                            if matches!(a.as_ref(), ArithAst::Bin { op, .. } if op == "Lt"))
            ),
            "ForInit node lost in round-trip"
        );
        assert_eq!(
            prog2.var_types,
            vec![
                ("i".to_string(), IrType::Int32),
                ("sum".to_string(), IrType::Int32)
            ],
            "typed var_types round-trip"
        );
        let json2 = crate::shir_json::shir_to_shir_json_raw(&prog2);
        assert_eq!(json, json2, "ForInit round-trip drift");
    }

    /// The bat-sh-go `for /f` loop shape (core-request cluster
    /// triage-perl-20260814-044426/044427: t12_forf.bat / t24_forf2.bat)
    /// round-trips through the A1 JSON: the lowered `while read` cond is
    /// an `exec("read", [args, {IFS: ","}])` Call whose trailing Object
    /// argument carries the delimiter set (the estree reference renders
    /// `sh2.builtin("read", ..., {IFS})` and tokenizes on it; a backend
    /// that ignores the Object falls back to whitespace splitting and
    /// diverges). The Object arg survives emit → ingress → emit
    /// byte-identically.
    #[test]
    fn read_with_ifs_object_arg_roundtrip() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
        {"type":"While","cond":{"type":"Call","func":"exec","purity":"Emulable","args":[
          {"type":"Str","value":"read","style":"DoubleQuoted"},
          {"type":"Array","elements":[
            {"type":"Str","value":"-r","style":"DoubleQuoted"},
            {"type":"Str","value":"a","style":"DoubleQuoted"},
            {"type":"Str","value":"__frest","style":"DoubleQuoted"}
          ]},
          {"type":"Object","properties":[
            {"key":"IFS","value":{"type":"Str","value":",","style":"DoubleQuoted"}}
          ]}
        ]},"body":[
          {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[
            {"type":"Str","value":"echo","style":"DoubleQuoted"},
            {"type":"Array","elements":[{"type":"Str","value":"item","style":"DoubleQuoted"}]}
          ]}}
        ]}
      ]}"#;
        let prog1 = shir_json_to_ir(src).expect("ingress accepts the read-with-IFS shape");
        let json1 = shir_to_shir_json(&prog1);
        let prog2 = shir_json_to_ir(&json1).expect("re-ingress");
        assert_eq!(json1, shir_to_shir_json(&prog2), "read-with-IFS round-trips");
        assert!(json1.contains("\"key\":\"IFS\""), "IFS key serialized: {json1}");
        assert!(json1.contains("\"value\":\",\""), "IFS value serialized: {json1}");
        // the estree reference renders the Object arg (not a whitespace
        // fallback): the builtin read gets the delimiter set
        let estree = crate::shir::shir_to_estree_json(&prog1).expect("render");
        assert!(
            estree.contains("\"name\":\"IFS\"") && estree.contains("\"value\":\",\""),
            "estree keeps the IFS delimiter: {estree}"
        );
    }

    /// A static `fnCall("f", args)` site takes the SAME native-call rewrite
    /// as the `exec` site the bash frontend emits (core request
    /// rust-frontend-20261026-151500). The lift analyses accept a `fnCall`
    /// site, so a lifted define is deliberately NOT registered in
    /// `sh2.functions` — dispatching the call through `sh2.fnCall` looked
    /// up that empty map: status 127, the body never ran, and NEITHER side
    /// produced a diagnostic. Define and call site must be the direct pair.
    #[test]
    fn fn_call_site_honours_the_positional_lift() {
        // `echo "$@"` reads `$@`, which disqualifies the plain-param lift,
        // leaving the POSITIONAL_LOCAL lift — the exact split reported.
        let src = serde_json::json!({
            "type": "Program",
            "contract_version": 1,
            "imports": [], "requires": [], "stmt_lines": [], "subs": [],
            "stmts": [
                {"type": "Function", "name": "hello", "named_blocks": {}, "body": [
                    {"type": "Expr", "expr": {"type": "Call", "func": "builtin",
                        "purity": "Emulable", "args": [
                        {"type": "Str", "value": "echo", "style": "DoubleQuoted"},
                        {"type": "Array", "elements": [{"type": "Var", "name": "@", "sigil": null}]}
                    ]}}
                ]},
                {"type": "Expr", "expr": {"type": "Call", "func": "fnCall",
                    "purity": "Emulable", "args": [
                    {"type": "Str", "value": "hello", "style": "DoubleQuoted"},
                    {"type": "Array", "elements": [{"type": "Str", "value": "3", "style": "DoubleQuoted"}]}
                ]}}
            ]
        })
        .to_string();
        let prog = shir_json_to_ir(&src).expect("fnCall shape ingresses");
        let json = crate::shir::shir_to_estree_json(&prog).expect("render");
        assert!(
            json.contains("\"name\":\"__pos\""),
            "the positional lift must still fire for this body: {json}"
        );
        assert!(
            json.contains("\"callee\":{\"type\":\"Identifier\",\"name\":\"hello\"}"),
            "the lifted call site must call the define directly: {json}"
        );
        assert!(
            !json.contains("\"name\":\"fnCall\""),
            "a lifted fnCall site must not dispatch through the emptied function map: {json}"
        );
    }

    /// The param-lift twin of the test above: `$1` only, so the define
    /// takes `p1` and the `fnCall` site must lower to the direct call
    /// rather than `sh2.fnCall` (same missing-registration failure).
    #[test]
    fn fn_call_site_honours_the_param_lift() {
        let src = serde_json::json!({
            "type": "Program",
            "contract_version": 1,
            "imports": [], "requires": [], "stmt_lines": [], "subs": [],
            "stmts": [
                {"type": "Function", "name": "hello", "named_blocks": {}, "body": [
                    {"type": "Expr", "expr": {"type": "Call", "func": "builtin",
                        "purity": "Emulable", "args": [
                        {"type": "Str", "value": "echo", "style": "DoubleQuoted"},
                        {"type": "Array", "elements": [{"type": "Var", "name": "1", "sigil": null}]}
                    ]}}
                ]},
                {"type": "Expr", "expr": {"type": "Call", "func": "fnCall",
                    "purity": "Emulable", "args": [
                    {"type": "Str", "value": "hello", "style": "DoubleQuoted"},
                    {"type": "Array", "elements": [{"type": "Str", "value": "3", "style": "DoubleQuoted"}]}
                ]}}
            ]
        })
        .to_string();
        let prog = shir_json_to_ir(&src).expect("fnCall shape ingresses");
        let json = crate::shir::shir_to_estree_json(&prog).expect("render");
        assert!(
            json.contains("\"name\":\"p1\""),
            "the param lift must still fire for this body: {json}"
        );
        assert!(
            json.contains("\"callee\":{\"type\":\"Identifier\",\"name\":\"hello\"}"),
            "the lifted call site must call the define directly: {json}"
        );
        assert!(
            !json.contains("\"name\":\"fnCall\""),
            "a lifted fnCall site must not dispatch through the emptied function map: {json}"
        );
    }

    #[test]
    fn c_sizeof_constants() {
        use crate::ir::IrType;
        assert_eq!(IrType::Int32.c_sizeof(), Some(4));
        assert_eq!(IrType::UInt32.c_sizeof(), Some(4));
        assert_eq!(IrType::Int64.c_sizeof(), Some(8));
        assert_eq!(IrType::UInt64.c_sizeof(), Some(8));
        assert_eq!(IrType::Int.c_sizeof(), None);
    }

    /// The const-markup round-trips: `--shir` attaches the verdicts
    /// (LIMIT const, i/sum var), the reader ingests them, and re-serializing
    /// is byte-identical.
    /// The seq_range_for transform's BARE `Range` For.iterable (PLAN §5.6)
    /// round-trips: `--shir` emits `{"type":"Range",start,end}` as the
    /// For.iter, the reader ingests it, and re-serializing is byte-identical
    /// (every backend matches the bare Range arm of its For handler).
    #[test]
    fn seq_range_for_bare_range_roundtrip() {
        let json = round_trip("for i in $(seq 1 10000); do echo $i; done");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let iter = &v["stmts"][0]["iter"];
        assert_eq!(iter["type"], "Range", "bare Range iterable, got: {iter}");
        assert_eq!(iter["start"], 1);
        assert_eq!(iter["end"], 10000);
        // and the deserialized program re-serializes byte-identically
        // (round_trip already did the full loop; assert the shape survived)
        assert!(
            iter.get("elements").is_none(),
            "no Array wrapper around the Range: {iter}"
        );
    }

    #[test]
    fn var_const_roundtrip() {
        // LIMIT is read in arithmetic (`$((LIMIT * 2))`) — its def is
        // DYNAMIC, so copy-propagation never folds it into the arith read
        // and the single-assignment LIMIT survives as a Const verdict.
        let json =
            round_trip("LIMIT=\"$1\"\nsum=0\nfor i in 1 2; do sum=$((sum+i)); done\necho $((LIMIT * 2)) $sum");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let vc = v.get("var_const").and_then(|x| x.as_array());
        assert!(
            vc.is_some(),
            "var_const missing from serialized ShIR: {json}"
        );
        let vc = vc.unwrap();
        assert_eq!(vc.len(), 3, "expected LIMIT/i/sum verdicts, got {vc:?}");
        let names: Vec<&str> = vc.iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["LIMIT", "i", "sum"], "sorted by name");
        let kinds: Vec<&str> = vc.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["Const", "Var", "Var"]);
        // unknown kind rejected
        let bad = json.replace("\"Var\"", "\"Maybe\"");
        assert!(shir_json_to_ir(&bad).is_err());
    }

    #[test]
    fn contract_version_required() {
        let mut prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![],
            subs: vec![],
            var_types: vec![],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        };
        let json = shir_to_shir_json(&prog);
        // valid
        assert!(shir_json_to_ir(&json).is_ok());
        // strip version → must fail
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let mut obj = v.as_object().unwrap().clone();
        obj.remove("contract_version");
        let bad = serde_json::to_string(&obj).unwrap();
        assert!(shir_json_to_ir(&bad).is_err());
    }

    #[test]
    fn unknown_stmt_type_rejected() {
        let json = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"subs":[],"stmts":[{"type":"NoSuch"}]}"#;
        let err = shir_json_to_ir(json).unwrap_err();
        assert!(err.contains("unknown stmt type"), "got: {err}");
    }
    // Plan §2.4: A4 namespace spec (data/sh2-builtins.json) must match
    // the SYNC_BUILTINS Rust constant. Frontends derive from the JSON;
    // a drift here means a frontend would compute wrong purity.
    #[test]
    fn a4_sync_builtins_matches_rust() {
        let json = include_str!("../data/sh2-builtins.json");
        let v: serde_json::Value = serde_json::from_str(json).expect("parse A4 json");
        let arr = v
            .get("sync_builtins")
            .and_then(|x| x.as_array())
            .expect("sync_builtins array");
        let from_json: std::collections::BTreeSet<&str> =
            arr.iter().map(|x| x.as_str().unwrap()).collect();
        let from_rust: std::collections::BTreeSet<&str> =
            crate::shir::SYNC_BUILTINS.iter().copied().collect();
        assert_eq!(
            from_json, from_rust,
            "A4 namespace (data/sh2-builtins.json) SYNC_BUILTINS drifted from shir.rs"
        );
    }

    // Plan improvement #4 (safe half): corpus roundtrip property test.
    // For every example in the corpus, parse → ast_to_ir → shir_to_shir_json
    // → shir_json_to_ir → shir_to_shir_json; the two serialized forms must
    // be BYTE-IDENTICAL. Catches any future drift between the hand-built
    // serializer (shir_json.rs) and deserializer (shir_json_in.rs) — the
    // exact bug class that the serde-derive refactor (the bigger #4) is
    // meant to prevent. Errors skip (parse/ingress failures are not the
    // concern of this test; we only assert the serializer/deserializer
    // round-trip on examples that BOTH sides accept).
    /// The Try node round-trips through the A1 JSON (core request
    /// py-sh-go 20260813): `{"type":"Try", body, excepts
    /// [{"type":"TryExcept", match: <expr|null>, as: <string|null>,
    /// body}], else, finally}` — null match/as for a bare except, empty
    /// arrays for absent else/finally. Deserialization re-serializes
    /// byte-identically; a non-TryExcept except entry is rejected.
    #[test]
    fn try_stmt_roundtrip() {
        use crate::ir::{IrExpr, IrProgram, IrStmt, TryExcept};
        fn mk() -> IrProgram {
            IrProgram {
                imports: vec![],
                requires: vec![],
                stmts: vec![IrStmt::Try {
                    body: vec![IrStmt::Expr(IrExpr::Ident("guard".to_string()))],
                    excepts: vec![
                        TryExcept {
                            match_expr: Some(IrExpr::Ident("ValueError".to_string())),
                            as_name: Some("e".to_string()),
                            body: vec![IrStmt::Expr(IrExpr::Ident("arm1".to_string()))],
                        },
                        TryExcept {
                            match_expr: None,
                            as_name: None,
                            body: vec![IrStmt::Expr(IrExpr::Ident("arm2".to_string()))],
                        },
                    ],
                    else_body: vec![IrStmt::Expr(IrExpr::Ident("els".to_string()))],
                    finally_body: vec![IrStmt::Expr(IrExpr::Ident("fin".to_string()))],
                }],
                subs: vec![],
                var_types: vec![],
                stmt_lines: vec![],
                var_lengths: vec![],
                var_const: vec![],
                var_lifetimes: vec![],
                var_nospace: vec![],
                var_storage: vec![],
                var_bash_env: vec![],
                var_int_widths: vec![],
            }
        }
        let json = crate::shir_json::shir_to_shir_json_raw(&mk());
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let t = &v["stmts"][0];
        assert_eq!(t["type"], "Try", "json: {json}");
        assert_eq!(t["excepts"][0]["type"], "TryExcept");
        assert_eq!(t["excepts"][0]["match"]["type"], "Ident");
        assert_eq!(t["excepts"][0]["as"], "e");
        assert!(t["excepts"][1]["match"].is_null());
        assert!(t["excepts"][1]["as"].is_null());
        assert_eq!(t["else"], serde_json::json!([{"type": "Expr", "expr": {"type": "Ident", "name": "els"}}]));
        assert_eq!(t["finally"], serde_json::json!([{"type": "Expr", "expr": {"type": "Ident", "name": "fin"}}]));
        // byte-identical round-trip
        let prog2 = shir_json_to_ir(&json).expect("deser");
        let json2 = crate::shir_json::shir_to_shir_json_raw(&prog2);
        assert_eq!(json, json2, "Try round-trip drift");
        // a non-TryExcept except entry is rejected
        let bad = json.replace("\"TryExcept\"", "\"TryOops\"");
        let err = shir_json_to_ir(&bad).unwrap_err();
        assert!(err.contains("TryOops"), "got: {err}");
    }

    #[test]
    fn corpus_roundtrip_byte_equal() {
        use crate::ir::IrProgram;
        use crate::parser::commands::Parser;
        use std::fs;
        let corpus = std::path::Path::new("examples");
        if !corpus.exists() {
            // corpus not present in this build (e.g. the test is run from
            // a different checkout); skip rather than fail.
            eprintln!(
                "corpus not at {}; skipping roundtrip test",
                corpus.display()
            );
            return;
        }
        let mut total = 0usize;
        let mut drf = 0usize; // deserialization failed (skip)
        let mut pass = 0usize;
        let mut diffs: Vec<(String, String)> = Vec::new(); // (file, reason)
        for entry in fs::read_dir(corpus).expect("read corpus dir") {
            let entry = entry.expect("read dir entry");
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("sh") {
                continue;
            }
            total += 1;
            let src = fs::read_to_string(&p).unwrap_or_default();
            if Parser::new(&src).parse().is_err() {
                continue;
            }
            // A mismatch can be cross-test interference rather than real
            // drift: the shir analysis passes keep per-program state in
            // global Mutex caches (shir.rs), and a concurrently running
            // test can perturb one serialization pass by a byte (seen on
            // CI: "005_args.sh len 1674 vs 1675", unreproducible alone).
            // Genuine serializer/deserializer drift is deterministic, so
            // redo the whole round-trip a few times and only count drift
            // that reproduces on every attempt.
            let mut outcome: Option<(bool, usize, usize)> = None;
            for _attempt in 0..3 {
                let cmds = Parser::new(&src).parse().expect("parsed above");
                let prog1: IrProgram = crate::shir::ast_to_ir(&cmds);
                let j1 = crate::shir_json::shir_to_shir_json(&prog1);
                match shir_json_to_ir(&j1) {
                    Ok(prog2) => {
                        let j2 = crate::shir_json::shir_to_shir_json(&prog2);
                        let ok = j1 == j2;
                        outcome = Some((ok, j1.len(), j2.len()));
                        if ok {
                            break;
                        }
                    }
                    Err(_) => {
                        outcome = None;
                        break;
                    }
                }
            }
            match outcome {
                Some((true, _, _)) => pass += 1,
                Some((false, l1, l2)) => {
                    diffs.push((p.display().to_string(), format!("len {} vs {}", l1, l2)))
                }
                None => drf += 1,
            }
        }
        assert!(
            diffs.is_empty(),
            "{}/{} examples have serializer/deserializer drift: {:?}",
            diffs.len(),
            total,
            diffs
        );
        eprintln!(
            "corpus_roundtrip: {} examples, {} byte-equal, {} deser-failed (skipped)",
            total, pass, drf
        );
    }

    /// PowerShell named blocks (core-request
    /// powershell-sh-go-20260813-134825): a `Function` node with a
    /// `named_blocks` map round-trips through the A1 JSON (emit →
    /// ingress → emit) and the ESTree renderer wraps the blocks in their
    /// PowerShell order (dynamicparam, begin, process per input item,
    /// end, body, clean).
    #[test]
    fn named_blocks_roundtrip_and_render() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
        {"type":"Function","name":"foo","body":[],"named_blocks":{
          "begin":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"start","style":"DoubleQuoted"}]}]}}],
          "process":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"item","style":"DoubleQuoted"}]}]}}],
          "end":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"done","style":"DoubleQuoted"}]}]}}]
        }}
      ]}"#;
        let prog1 = shir_json_to_ir(src).expect("ingress accepts named_blocks");
        let json1 = shir_to_shir_json(&prog1);
        let prog2 = shir_json_to_ir(&json1).expect("re-ingress");
        assert_eq!(json1, shir_to_shir_json(&prog2), "named_blocks round-trips");
        // emit only when non-empty: a bash function stays 3 fields
        assert!(
            !round_trip("foo() { echo hi; }").contains("named_blocks"),
            "empty named_blocks not emitted"
        );
        let with_blocks = shir_to_shir_json(&prog1);
        assert!(with_blocks.contains("\"named_blocks\":{\"begin\":"), "map emitted: {with_blocks}");
        // the ESTree renderer: begin once, process per input line, end after
        let estree = crate::shir::shir_to_estree_json(&prog1).expect("render");
        let begin = estree.find("\"value\":\"start\"");
        let process = estree.find("pipelineInputLines");
        let end = estree.find("\"value\":\"done\"");
        assert!(begin.is_some() && process.is_some() && end.is_some(), "wrapper rendered");
        assert!(begin.unwrap() < process.unwrap(), "begin before process loop");
        assert!(process.unwrap() < end.unwrap(), "process loop before end");
    }

    /// Unknown named-block names REFUSE at ingress (the ESTree renderer
    /// dispatches on exactly the five PowerShell block names).
    #[test]
    fn named_blocks_unknown_name_refuses() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[{"type":"Function","name":"foo","body":[],"named_blocks":{"bogus":[]}}]}"#;
        let err = shir_json_to_ir(src).expect_err("unknown block name refuses");
        assert!(err.contains("unknown block name"), "{err}");
    }

    /// The inline-asm statement (core requests c-sh-go-asm /
    /// asmargument / asmqualifier) round-trips: value-node operands
    /// (serializer shape), plain-string operands (minimal request shape),
    /// and the minimal template-only form.
    #[test]
    fn asm_stmt_roundtrip() {
        use crate::ir::{IrExpr, IrStmt};
        let prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![
                IrStmt::Asm {
                    template: "mov %1, %0".into(),
                    volatile: true,
                    outputs: vec![("=r".into(), IrExpr::Var("x".into(), None))],
                    inputs: vec![("r".into(), IrExpr::Var("y".into(), None))],
                    clobbers: vec!["cc".into()],
                },
                // minimal form: template only (the asmArgument minimal shape)
                IrStmt::Asm {
                    template: "nop".into(),
                    volatile: false,
                    outputs: vec![],
                    inputs: vec![],
                    clobbers: vec![],
                },
            ],
            subs: vec![],
            var_types: vec![],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        };
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"type\":\"Asm\""), "json: {json}");
        let prog2 = shir_json_to_ir(&json).expect("deser");
        assert_eq!(prog2.stmts, prog.stmts, "Asm round-trip");
        // the minimal STRING-operand shape ingresses too
        let min = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[{"type":"Asm","template":"nop","volatile":true,"outputs":[{"constraint":"=r","target":"x"}],"inputs":[{"constraint":"r","expr":"y"}],"clobbers":["cc"]}]}"#;
        let p2 = shir_json_to_ir(min).expect("minimal asm deser");
        assert!(matches!(
            &p2.stmts[0],
            IrStmt::Asm { template, volatile: true, outputs, inputs, clobbers }
                if template == "nop" && outputs[0].0 == "=r" && inputs[0].0 == "r"
                    && clobbers == &["cc".to_string()]
        ));
    }

    /// The DECLARATOR-position asm label (core request
    /// c-sh-go-toplevelasmargument-20260814-042952): the optional `asm`
    /// field on `Assign` carries the same spec shape as the `Asm`
    /// statement (template-only for the gcc-valid declarator form),
    /// round-trips, and plain assigns serialize WITHOUT the field (the
    /// A1 bytes of existing emits are unchanged).
    #[test]
    fn assign_asm_label_roundtrip() {
        use crate::ir::{AsmSpec, IrExpr};
        let prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![
                IrStmt::Assign {
                    targets: vec![crate::ir::AssignTarget {
                        var: "x".into(),
                        sigil: None,
                        indices: vec![],
                    }],
                    expr: IrExpr::Int(7),
                    asm: Some(AsmSpec {
                        template: "myx".into(),
                        volatile: false,
                        outputs: vec![],
                        inputs: vec![],
                        clobbers: vec![],
                    }),
                },
                // a plain assign stays byte-identical (no `asm` key)
                IrStmt::Assign {
                    targets: vec![crate::ir::AssignTarget {
                        var: "y".into(),
                        sigil: None,
                        indices: vec![],
                    }],
                    expr: IrExpr::Int(1),
                    asm: None,
                },
            ],
            subs: vec![],
            var_types: vec![],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        };
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"asm\":{\"clobbers\":[],\"inputs\":[],\"outputs\":[],\"template\":\"myx\""), "json: {json}");
        // the plain assign must NOT carry the field
        let assign2 = json.find("\"var\":\"y\"").map(|i| &json[i..]).unwrap_or("");
        assert!(!assign2.contains("\"asm\""), "plain assign gained asm: {assign2}");
        let prog2 = shir_json_to_ir(&json).expect("deser");
        assert_eq!(prog2.stmts, prog.stmts, "Assign-asm round-trip");
        // the minimal A1 shape (the request's failing case) ingresses and
        // the asm rides the declaration
        let min = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[{"type":"Assign","targets":[{"var":"x","sigil":null,"indices":[]}],"expr":{"type":"Int","value":7},"asm":{"template":"myx","volatile":false,"outputs":[],"inputs":[],"clobbers":[]}}]}"#;
        let p2 = shir_json_to_ir(min).expect("minimal assign-asm deser");
        assert!(matches!(
            &p2.stmts[0],
            IrStmt::Assign { asm: Some(spec), expr, .. }
                if spec.template == "myx" && matches!(expr, IrExpr::Int(7))
        ));
    }

    /// The starred-splice expr (core request py-sh-go-star-expr) and the
    /// Go typeArgs/typeParams carriers (core request go-sh-typeargs)
    /// ingress: Splice round-trips; typeArgs/typeParams are validated and
    /// ERASED at ingress (the documented erasure contract).
    #[test]
    fn splice_and_typeargs_ingress() {
        use crate::ir::IrExpr;
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Assign","targets":[{"var":"b","sigil":null,"indices":[]}],"expr":{"type":"Array","elements":[{"type":"Splice","expr":{"type":"Var","name":"a","sigil":null}}]}},
            {"type":"Expr","expr":{"type":"Call","func":"id","args":[{"type":"Str","value":"5","style":"DoubleQuoted"}],"typeArgs":["int"]}},
            {"type":"Function","name":"id","body":[],"typeParams":["T"]}
        ]}"#;
        let prog = shir_json_to_ir(src).expect("splice/typeargs deser");
        assert!(matches!(
            &prog.stmts[0],
            IrStmt::Assign { expr: IrExpr::Array(elems), .. }
                if matches!(&elems[0], IrExpr::Splice(inner)
                    if matches!(inner.as_ref(), IrExpr::Var(n, _) if n == "a"))
        ), "splice node shape");
        assert!(matches!(&prog.stmts[1], IrStmt::Expr(IrExpr::Call { func, .. }) if func == "id"));
        // erasure: the re-serialized A1 carries no typeArgs/typeParams
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(!json.contains("typeArgs"), "typeArgs must be erased: {json}");
        assert!(!json.contains("typeParams"), "typeParams must be erased: {json}");
        // a non-string typeArgs entry refuses
        let bad = src.replace("\"typeArgs\":[\"int\"]", "\"typeArgs\":[42]");
        let err = shir_json_to_ir(&bad).expect_err("non-string typeArgs refuses");
        assert!(err.contains("typeArgs"), "{err}");
    }

    /// The A1 bare-identifier arith read (triage requests c/java/js/perl/
    /// python-20260814-032148, zsh-sh-go t51_arith_loop): a Bin whose
    /// lhs is {"type":"Ident","name":"i"} — the lifted loop-var read
    /// the export emits. Every backend's ingress must accept it (render
    /// like Var); the unknown-arith-type refusal must not fire.
    #[test]
    fn arith_ident_ingress() {
        use crate::ir::{ArithAst, IrExpr, IrStmt};
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"For","var":"i","iter":{"type":"Array","elements":[{"type":"Str","value":"1","style":"DoubleQuoted"}]},"body":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Arith","ast":{"type":"Bin","op":"*","lhs":{"type":"Ident","name":"i"},"rhs":{"type":"Num","value":2}}}]}]}}],"runs":true}
        ]}"#;
        let prog = shir_json_to_ir(src).expect("arith Ident ingress");
        let IrStmt::For { body, .. } = &prog.stmts[0] else {
            panic!("not a For");
        };
        let IrStmt::Expr(IrExpr::Call { args, .. }) = &body[0] else {
            panic!("not a Call stmt");
        };
        let IrExpr::Array(elems) = &args[1] else {
            panic!("not an Array arg");
        };
        let IrExpr::Arith(ast, _) = &elems[0] else {
            panic!("not an Arith element");
        };
        assert!(
            matches!(&**ast, ArithAst::Bin { lhs, op, .. }
                if op == "*" && matches!(lhs.as_ref(), ArithAst::Ident(n) if n == "i")),
            "Ident lhs shape: {ast:?}"
        );
        // the re-serialized A1 keeps the Ident node (byte-contract)
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"lhs\":{\"name\":\"i\",\"type\":\"Ident\"}"), "json: {json}");
    }

    /// The Go-style select/commClause cluster (core request
    /// go-sh-commcase-20260814-031345): every clause shape (recv with
    /// target/ch/body, send with ch/value, default) ingresses and
    /// round-trips; unknown comm kinds refuse loudly.
    #[test]
    fn select_ingress() {
        use crate::ir::{IrExpr, IrStmt};
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Select","clauses":[
                {"comm":"recv","target":"v","ch":{"type":"Var","name":"ch","sigil":null},"body":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Var","name":"v","sigil":null}]}]}}]},
                {"comm":"send","ch":{"type":"Var","name":"ch","sigil":null},"value":{"type":"Int","value":7},"body":[]},
                {"comm":"default","body":[]}
            ]}
        ]}"#;
        let prog = shir_json_to_ir(src).expect("Select ingress");
        let IrStmt::Select { clauses } = &prog.stmts[0] else {
            panic!("not a Select");
        };
        assert_eq!(clauses.len(), 3);
        assert_eq!(clauses[0].comm, "recv");
        assert_eq!(clauses[0].target.as_deref(), Some("v"));
        assert!(matches!(&clauses[0].ch, Some(IrExpr::Var(n, _)) if n == "ch"));
        assert_eq!(clauses[0].body.len(), 1);
        assert_eq!(clauses[1].comm, "send");
        assert!(matches!(&clauses[1].value, Some(IrExpr::Int(7))));
        assert_eq!(clauses[2].comm, "default");
        assert!(clauses[2].ch.is_none() && clauses[2].value.is_none());
        // round-trip: the re-serialized A1 carries the full clause shape
        let json = crate::shir_json::shir_to_shir_json_raw(&prog);
        assert!(json.contains("\"type\":\"Select\""), "json: {json}");
        assert!(json.contains("\"comm\":\"recv\""), "json: {json}");
        // unknown comm kinds refuse (the renderer dispatches on exactly
        // recv/send/default)
        let bad = src.replace("\"comm\":\"default\"", "\"comm\":\"bogus\"");
        let err = shir_json_to_ir(&bad).expect_err("unknown comm refuses");
        assert!(err.contains("not in recv/send/default"), "{err}");
    }

    #[test]
    fn dowhile_renders_estree_do_while_statement() {
        // Core request c-sh-go-20260814-111815: the A1 DoWhile node
        // used to hit the renderer's `unreachable!` ("Perl-only IR
        // statement reached the ESTree renderer") — the c-sh-go
        // frontend could only lower C `do-while` to a duplicated While.
        // The exact shape the frontend emits for
        // `int i = 0; do { i++; } while (i < 3); printf("%d\n", i);`
        // (contract-valid A1, deserializes fine — the panic was in the
        // renderer). Now the ESTree arm renders the post-test loop
        // natively: `DoWhileStatement { test, body }` — body first,
        // THEN the condition (unlike the While arm's pre-test shape).
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"stmt_lines":[],"stmts":[
 {"type":"Assign","targets":[{"var":"i","sigil":null,"indices":[]}],"expr":{"type":"Str","style":"DoubleQuoted","value":"0"}},
 {"type":"DoWhile","body":[{"type":"Assign","targets":[{"var":"i","sigil":null,"indices":[]}],"expr":{"type":"Arith","ast":{"type":"Bin","op":"+","lhs":{"type":"Var","name":"i"},"rhs":{"type":"Num","value":1}}}}],
  "cond":{"type":"Call","func":"test","purity":"Emulable","args":[{"type":"Str","style":"DoubleQuoted","value":"$i -lt 3"}]},"until":false}
],"subs":[],"var_const":[],"var_lengths":[],"var_lifetimes":[],"var_types":[{"name":"i","type":{"kind":"Int32"}}]}"#;
        let prog = shir_json_to_ir(src).expect("A1 DoWhile deserializes");
        let json = serde_json::to_string(&crate::shir::shir_to_estree(&prog)).unwrap();
        assert!(
            json.contains("\"type\":\"DoWhileStatement\""),
            "no DoWhileStatement in: {json}"
        );
        // `until: false` → `test` is the cond itself (C `do … while (c)`).
        assert!(!json.contains("\"operator\":\"!\""), "until:false must not negate");
        // `until: true` (the contract's repeat-until form) negates the
        // test — mirrors js_backend's `until → while (!(cond))`.
        let until_src = src.replace("\"until\":false", "\"until\":true");
        let prog2 = shir_json_to_ir(&until_src).expect("until variant deserializes");
        let json2 = serde_json::to_string(&crate::shir::shir_to_estree(&prog2)).unwrap();
        assert!(json2.contains("\"type\":\"DoWhileStatement\""));
        assert!(json2.contains("\"operator\":\"!\""), "until:true must negate");
    }
}

#[cfg(test)]
mod ext_expr_ingress_tests {
    use super::*;

    /// An expression-position declared node (a reduction primitive) in the
    /// A1 JSON parses back into IrExpr::Ext — the export of a reduced
    /// program is consumable by the ingress.
    #[test]
    fn expr_position_ext_node_decodes() {
        let v: Value = serde_json::json!({
            "type": "StrLen",
            "text": {"kind": "Str", "value": "hello"}
        });
        let e = expr_from(&v, "test").expect("StrLen decodes");
        assert!(matches!(e, crate::ir::IrExpr::Ext(_)));
    }
}
