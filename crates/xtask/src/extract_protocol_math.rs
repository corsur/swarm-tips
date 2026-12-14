//! Deterministic Rust AST (`syn`) -> Lean 4 (`v4.33.0-rc2`) extractor for
//! `crates/protocol-math/src/lib.rs` -> `SwarmProofs.Chains.ProtocolMath.Defs.V3`.
//!
//! Eliminates the hand-transcription gap between live Rust settlement arithmetic
//! and Lean 4 specifications by translating the parsed Rust AST directly into
//! self-contained `UInt64`/`Option` Lean 4 definitions preserving exact `u64`
//! (`2^64 - 1`) and `u128` (`2^128 - 1`) overflow, underflow, and division-by-zero
//! semantics, using explicit static type tracking over parameters, constants,
//! `let` bindings, widening casts, range-guarded narrowing casts, and
//! parenthesized expressions.
//!
//! Frozen `SwarmProofs.Chains.ProtocolMath.Defs.V1` and `Defs.V2` are NEVER
//! overwritten; their SHA-256 immutability is verified on every extraction/check run.

use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use syn::{
    Attribute, BinOp, Block, Expr, ExprBinary, ExprBlock, ExprCall, ExprCast, ExprField, ExprIf,
    ExprLit, ExprMatch, ExprMethodCall, ExprParen, ExprPath, ExprReturn, ExprStruct, ExprTry,
    FnArg, Item, ItemConst, ItemEnum, ItemFn, ItemStruct, Lit, Pat, ReturnType, Stmt, Type, UnOp,
    Visibility,
};

pub const PROTOCOL_MATH_REL_RS: &str = "crates/protocol-math/src/lib.rs";
pub const PROTOCOL_MATH_V1_REL_LEAN: &str =
    "proofs/SwarmProofs/SwarmProofs/Chains/ProtocolMath/Defs/V1.lean";
pub const PROTOCOL_MATH_V1_FROZEN_SHA256: &str =
    "b262371196d872e244cd60b44dabfd3654f10a247ad75226e85bc9d55bb40e5c";
pub const PROTOCOL_MATH_V2_REL_LEAN: &str =
    "proofs/SwarmProofs/SwarmProofs/Chains/ProtocolMath/Defs/V2.lean";
pub const PROTOCOL_MATH_V2_FROZEN_SHA256: &str =
    "c2ed0edefe871ee8ab937cc96b09b5605f74163c8fcdd0f26ba1a899f724fdf2";
pub const PROTOCOL_MATH_V3_REL_LEAN: &str =
    "proofs/SwarmProofs/SwarmProofs/Chains/ProtocolMath/Defs/V3.lean";
pub const PROTOCOL_MATH_V3_FROZEN_SHA256: &str =
    "065e96fe21d41b9fd0c6bce132bb46b901332e3df0d55cf40cd67e7ef03b0b5f";
pub const PROTOCOL_MATH_REL_LEAN: &str =
    "proofs/SwarmProofs/SwarmProofs/Chains/ProtocolMath/Defs/V4.lean";

#[derive(Debug, Clone, PartialEq, Eq)]
enum RustType {
    U64,
    U128,
    Bool,
    Named(String),
    Option(Box<RustType>),
    Unit,
}

#[derive(Debug, Clone, Default)]
struct TypeEnv {
    consts: BTreeMap<String, RustType>,
    fn_returns: BTreeMap<String, RustType>,
    struct_fields: BTreeMap<String, BTreeMap<String, RustType>>,
    locals: BTreeMap<String, RustType>,
    u64_bounded_u128s: BTreeSet<String>,
}

impl TypeEnv {
    fn with_local(&self, name: String, ty: RustType) -> Self {
        let mut next = self.clone();
        next.u64_bounded_u128s.remove(&name);
        next.locals.insert(name, ty);
        next
    }

    fn with_u64_bounded_u128(&self, name: String) -> Self {
        let mut next = self.clone();
        next.u64_bounded_u128s.insert(name);
        next
    }

    fn lookup_value(&self, ident: &str) -> Option<&RustType> {
        self.locals.get(ident).or_else(|| self.consts.get(ident))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn is_pub(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

fn is_allowed_non_prod_cfg_mod(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let mut allowed = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("test") || meta.path.is_ident("kani") {
                allowed = true;
            }
            Ok(())
        });
        allowed
    })
}

fn parse_rust_type(ty: &Type) -> Result<RustType> {
    match ty {
        Type::Path(tp) => {
            ensure!(tp.qself.is_none(), "qualified type paths are not supported");
            let seg = tp
                .path
                .segments
                .last()
                .ok_or_else(|| anyhow!("empty type path"))?;
            let ident = seg.ident.to_string();
            match ident.as_str() {
                "u64" => Ok(RustType::U64),
                "u128" => Ok(RustType::U128),
                "bool" => Ok(RustType::Bool),
                "Option" => match &seg.arguments {
                    syn::PathArguments::AngleBracketed(ab) if ab.args.len() == 1 => {
                        if let Some(syn::GenericArgument::Type(inner)) = ab.args.first() {
                            Ok(RustType::Option(Box::new(parse_rust_type(inner)?)))
                        } else {
                            bail!("Option generic arg must be a type")
                        }
                    }
                    _ => bail!("Option must have exactly one type argument"),
                },
                other => Ok(RustType::Named(other.to_owned())),
            }
        }
        _ => bail!("unsupported Rust type in protocol-math"),
    }
}

fn render_lean_type(ty: &RustType) -> String {
    match ty {
        RustType::U64 => "UInt64".to_owned(),
        RustType::U128 => "Nat".to_owned(),
        RustType::Bool => "Bool".to_owned(),
        RustType::Named(name) => name.clone(),
        RustType::Option(inner) => format!("Option {}", render_lean_type(inner)),
        RustType::Unit => "Unit".to_owned(),
    }
}

fn translate_type(ty: &Type) -> Result<String> {
    Ok(render_lean_type(&parse_rust_type(ty)?))
}

fn parse_return_type(ret: &ReturnType) -> Result<RustType> {
    match ret {
        ReturnType::Default => Ok(RustType::Unit),
        ReturnType::Type(_, ty) => parse_rust_type(ty),
    }
}

fn is_option_return(ret: &ReturnType) -> Result<bool> {
    Ok(matches!(parse_return_type(ret)?, RustType::Option(_)))
}

fn infer_int_lit_type(lit_int: &syn::LitInt) -> Result<RustType> {
    match lit_int.suffix() {
        "" | "u64" => Ok(RustType::U64),
        "u128" => Ok(RustType::U128),
        other => bail!("unsupported integer literal suffix `{other}` in protocol-math"),
    }
}

fn translate_int_lit(lit_int: &syn::LitInt) -> Result<(String, RustType)> {
    match infer_int_lit_type(lit_int)? {
        RustType::U64 => {
            let val: u64 = lit_int
                .base10_parse()
                .context("protocol-math u64 integer literal must fit in u64")?;
            Ok((format!("({val} : UInt64)"), RustType::U64))
        }
        RustType::U128 => {
            let val: u128 = lit_int
                .base10_parse()
                .context("protocol-math u128 integer literal must fit in u128")?;
            Ok((format!("({val} : Nat)"), RustType::U128))
        }
        _ => bail!("unexpected inferred integer literal type"),
    }
}

fn strip_parens(mut expr: &Expr) -> &Expr {
    while let Expr::Paren(ExprParen { expr: inner, .. }) = expr {
        expr = inner;
    }
    expr
}

fn extract_single_ident(expr: &Expr) -> Option<String> {
    let Expr::Path(ExprPath { path, qself, .. }) = strip_parens(expr) else {
        return None;
    };
    if qself.is_some() || path.segments.len() != 1 {
        return None;
    }
    path.segments.first().map(|s| s.ident.to_string())
}

fn is_u64_max_path(expr: &Expr) -> bool {
    let Expr::Path(ExprPath { path, qself, .. }) = strip_parens(expr) else {
        return false;
    };
    if qself.is_some() || path.segments.len() != 2 {
        return false;
    }
    let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    matches!(segs.as_slice(), [ty, name] if ty == "u64" && name == "MAX")
}

fn is_u64_max_as_u128(expr: &Expr) -> bool {
    let Expr::Cast(ExprCast {
        expr: inner, ty, ..
    }) = strip_parens(expr)
    else {
        return false;
    };
    matches!(parse_rust_type(ty), Ok(RustType::U128)) && is_u64_max_path(inner)
}

fn is_return_none_block(block: &Block) -> bool {
    if block.stmts.len() != 1 {
        return false;
    }
    let Some(Stmt::Expr(
        Expr::Return(ExprReturn {
            expr: Some(ret), ..
        }),
        _,
    )) = block.stmts.first()
    else {
        return false;
    };
    extract_single_ident(ret).as_deref() == Some("None")
}

/// Recognizes an explicit upper-bound guard `if <ident> > u64::MAX as u128 { return None; }`
/// on a `u128` local so the continuation may soundly narrow `<ident> as u64`.
fn extract_u64_max_upper_bound_guard(
    cond: &Expr,
    then_branch: &Block,
    env: &TypeEnv,
) -> Option<String> {
    if !is_return_none_block(then_branch) {
        return None;
    }
    let Expr::Binary(ExprBinary {
        left,
        op: BinOp::Gt(_),
        right,
        ..
    }) = strip_parens(cond)
    else {
        return None;
    };
    let ident = extract_single_ident(left)?;
    if env.lookup_value(&ident) != Some(&RustType::U128) {
        return None;
    }
    if !is_u64_max_as_u128(right) {
        return None;
    }
    Some(ident)
}

fn infer_expr_type(expr: &Expr, env: &TypeEnv) -> Result<RustType> {
    match expr {
        Expr::Paren(ExprParen { expr, .. }) => infer_expr_type(expr, env),
        Expr::Lit(ExprLit { lit, .. }) => match lit {
            Lit::Int(li) => infer_int_lit_type(li),
            Lit::Bool(_) => Ok(RustType::Bool),
            _ => bail!("unsupported literal in protocol-math"),
        },
        Expr::Path(ExprPath { path, qself, .. }) => {
            ensure!(qself.is_none(), "qualified expr paths are not supported");
            let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
            match segs.as_slice() {
                [single] if single == "None" => Ok(RustType::Option(Box::new(RustType::Unit))),
                [single] => env
                    .lookup_value(single)
                    .cloned()
                    .ok_or_else(|| anyhow!("unknown identifier `{single}` during type inference")),
                [ty, name] if ty == "u64" && name == "MAX" => Ok(RustType::U64),
                [enum_ty, _variant] => Ok(RustType::Named(enum_ty.clone())),
                other => bail!("unsupported path expression: {:?}", other),
            }
        }
        Expr::Field(ExprField { base, member, .. }) => {
            let base_ty = infer_expr_type(base, env)?;
            let RustType::Named(struct_name) = base_ty else {
                bail!("field access on non-struct type {:?}", base_ty);
            };
            let field_name = match member {
                syn::Member::Named(id) => id.to_string(),
                syn::Member::Unnamed(_) => bail!("tuple struct field access is not supported"),
            };
            let fields = env
                .struct_fields
                .get(&struct_name)
                .ok_or_else(|| anyhow!("unknown struct `{struct_name}` in field access"))?;
            fields
                .get(&field_name)
                .cloned()
                .ok_or_else(|| anyhow!("unknown field `{struct_name}.{field_name}`"))
        }
        Expr::Unary(u) => match u.op {
            UnOp::Not(_) => Ok(RustType::Bool),
            _ => bail!("unsupported unary op in protocol-math"),
        },
        Expr::Binary(ExprBinary { op, .. }) => match op {
            BinOp::Eq(_)
            | BinOp::Ne(_)
            | BinOp::Lt(_)
            | BinOp::Le(_)
            | BinOp::Gt(_)
            | BinOp::Ge(_)
            | BinOp::And(_)
            | BinOp::Or(_) => Ok(RustType::Bool),
            _ => bail!(
                "unchecked binary arithmetic is forbidden in protocol-math; use checked_*/saturating_*"
            ),
        },
        Expr::Cast(ExprCast { expr, ty, .. }) => {
            let target = parse_rust_type(ty)?;
            let src_ty = infer_expr_type(expr, env)?;
            match (&src_ty, &target) {
                (RustType::U64, RustType::U128) => Ok(RustType::U128),
                (RustType::U128, RustType::U64) => {
                    let Some(ident) = extract_single_ident(expr) else {
                        bail!(
                            "narrowing cast `as u64` is only permitted on a local guarded by `if x > u64::MAX as u128 {{ return None; }}`"
                        );
                    };
                    ensure!(
                        env.u64_bounded_u128s.contains(&ident),
                        "unguarded narrowing cast `{ident} as u64` is forbidden; guard with `if {ident} > u64::MAX as u128 {{ return None; }}`"
                    );
                    Ok(RustType::U64)
                }
                _ => bail!(
                    "unsupported cast from {:?} to `as {}` (only `u64 as u128` and range-guarded `u128 as u64` are supported)",
                    src_ty,
                    render_lean_type(&target)
                ),
            }
        }
        Expr::Try(ExprTry { expr, .. }) => match infer_expr_type(expr, env)? {
            RustType::Option(inner) => Ok(*inner),
            other => bail!("`?` operator requires Option expression, got {:?}", other),
        },
        Expr::MethodCall(ExprMethodCall {
            receiver,
            method,
            args,
            ..
        }) => {
            let recv_ty = infer_expr_type(receiver, env)?;
            let m = method.to_string();
            match (m.as_str(), args.len()) {
                ("checked_add" | "checked_sub" | "checked_mul" | "checked_div", 1) => {
                    match recv_ty {
                        RustType::U64 => Ok(RustType::Option(Box::new(RustType::U64))),
                        RustType::U128 => Ok(RustType::Option(Box::new(RustType::U128))),
                        other => bail!(
                            "checked arithmetic method `{m}` requires u64 or u128 receiver, got {:?}",
                            other
                        ),
                    }
                }
                ("saturating_add" | "saturating_sub" | "min", 1) => {
                    ensure!(
                        recv_ty == RustType::U64,
                        "method `{m}` requires u64 receiver, got {:?}",
                        recv_ty
                    );
                    Ok(RustType::U64)
                }
                ("ok", 0) => Ok(recv_ty),
                _ => bail!("unsupported method call `{m}` in protocol-math"),
            }
        }
        Expr::Call(ExprCall { func, args, .. }) => {
            let f = match func.as_ref() {
                Expr::Path(ep) => ep
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::"),
                _ => bail!("unsupported call target in protocol-math"),
            };
            match f.as_str() {
                "Some" => {
                    ensure!(args.len() == 1, "`Some` requires exactly 1 argument");
                    let inner = infer_expr_type(&args[0], env)?;
                    Ok(RustType::Option(Box::new(inner)))
                }
                "u64::try_from" => {
                    ensure!(
                        args.len() == 1,
                        "`u64::try_from` requires exactly 1 argument"
                    );
                    Ok(RustType::Option(Box::new(RustType::U64)))
                }
                fn_name => env
                    .fn_returns
                    .get(fn_name)
                    .cloned()
                    .ok_or_else(|| anyhow!("unknown function `{fn_name}` during type inference")),
            }
        }
        Expr::Struct(ExprStruct { path, .. }) => {
            let ty_name = path
                .segments
                .last()
                .ok_or_else(|| anyhow!("empty struct path"))?
                .ident
                .to_string();
            Ok(RustType::Named(ty_name))
        }
        Expr::Return(ExprReturn { expr, .. }) => {
            let inner = expr
                .as_deref()
                .ok_or_else(|| anyhow!("bare `return;` is not supported"))?;
            infer_expr_type(inner, env)
        }
        Expr::If(ExprIf { then_branch, .. }) => infer_block_type(then_branch, env),
        Expr::Match(ExprMatch { arms, .. }) => {
            let first = arms
                .first()
                .ok_or_else(|| anyhow!("empty match in protocol-math"))?;
            infer_expr_type(&first.body, env)
        }
        Expr::Block(ExprBlock { block, .. }) => infer_block_type(block, env),
        Expr::Unsafe(_) => bail!("`unsafe` expressions are strictly forbidden in protocol-math"),
        _ => bail!("unsupported expression in protocol-math"),
    }
}

fn infer_block_type(block: &Block, env: &TypeEnv) -> Result<RustType> {
    infer_stmts_type(&block.stmts, env)
}

fn extract_local_binding_name_and_type(
    pat: &Pat,
    init_expr: &Expr,
    env: &TypeEnv,
) -> Result<(String, RustType)> {
    let (name, annotated_ty) = match pat {
        Pat::Ident(pi) => (pi.ident.to_string(), None),
        Pat::Type(pt) => {
            let inner_name = match pt.pat.as_ref() {
                Pat::Ident(pi) => pi.ident.to_string(),
                _ => bail!("unsupported typed let pattern in protocol-math"),
            };
            (inner_name, Some(parse_rust_type(&pt.ty)?))
        }
        _ => bail!("unsupported let pattern in protocol-math"),
    };
    let inferred = infer_expr_type(init_expr, env)?;
    if let Some(expected) = annotated_ty {
        ensure!(
            inferred == expected,
            "let binding `{name}` type annotation {:?} does not match inferred type {:?}",
            expected,
            inferred
        );
    }
    Ok((name, inferred))
}

fn infer_stmts_type(stmts: &[Stmt], env: &TypeEnv) -> Result<RustType> {
    if stmts.is_empty() {
        bail!("empty block in protocol-math");
    }
    let first = &stmts[0];
    let rest = &stmts[1..];
    match first {
        Stmt::Local(local) => {
            let init = local
                .init
                .as_ref()
                .ok_or_else(|| anyhow!("uninitialized let binding not supported"))?;
            let (name, bound_ty) =
                extract_local_binding_name_and_type(&local.pat, &init.expr, env)?;
            let next_env = env.with_local(name, bound_ty);
            infer_stmts_type(rest, &next_env)
        }
        Stmt::Expr(
            Expr::If(ExprIf {
                cond,
                then_branch,
                else_branch: None,
                ..
            }),
            _,
        ) => {
            if let Some(bounded) = extract_u64_max_upper_bound_guard(cond, then_branch, env) {
                let next_env = env.with_u64_bounded_u128(bounded);
                infer_stmts_type(rest, &next_env)
            } else {
                infer_stmts_type(rest, env)
            }
        }
        Stmt::Expr(expr, _) => infer_expr_type(expr, env),
        _ => bail!("unsupported statement in protocol-math"),
    }
}

fn translate_expr(expr: &Expr, in_option_do: bool, env: &TypeEnv) -> Result<String> {
    match expr {
        Expr::Paren(ExprParen { expr, .. }) => {
            Ok(format!("({})", translate_expr(expr, false, env)?))
        }
        Expr::Lit(ExprLit { lit, .. }) => match lit {
            Lit::Int(li) => Ok(translate_int_lit(li)?.0),
            Lit::Bool(lb) => Ok(if lb.value { "true" } else { "false" }.to_owned()),
            _ => bail!("unsupported literal in protocol-math"),
        },
        Expr::Path(ExprPath { path, qself, .. }) => {
            ensure!(qself.is_none(), "qualified expr paths are not supported");
            let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
            match segs.as_slice() {
                [single] if single == "None" => Ok("none".to_owned()),
                [single] => Ok(single.clone()),
                [ty, name] if ty == "u64" && name == "MAX" => {
                    Ok("(18446744073709551615 : UInt64)".to_owned())
                }
                [enum_ty, variant] => Ok(format!("{enum_ty}.{variant}")),
                other => bail!("unsupported path expression: {:?}", other),
            }
        }
        Expr::Field(ExprField { base, member, .. }) => {
            let b = translate_expr(base, false, env)?;
            let m = match member {
                syn::Member::Named(id) => id.to_string(),
                syn::Member::Unnamed(idx) => idx.index.to_string(),
            };
            Ok(format!("{b}.{m}"))
        }
        Expr::Unary(u) => match u.op {
            UnOp::Not(_) => Ok(format!("(!({}))", translate_expr(&u.expr, false, env)?)),
            _ => bail!("unsupported unary op in protocol-math"),
        },
        Expr::Binary(ExprBinary {
            left, op, right, ..
        }) => {
            let l = translate_expr(left, false, env)?;
            let r = translate_expr(right, false, env)?;
            let lean_op = match op {
                BinOp::Eq(_) => "==",
                BinOp::Ne(_) => "!=",
                BinOp::Lt(_) => "<",
                BinOp::Le(_) => "<=",
                BinOp::Gt(_) => ">",
                BinOp::Ge(_) => ">=",
                BinOp::And(_) => "&&",
                BinOp::Or(_) => "||",
                _ => bail!(
                    "unchecked binary arithmetic is forbidden in protocol-math; use checked_*/saturating_*"
                ),
            };
            Ok(format!("({l} {lean_op} {r})"))
        }
        Expr::Cast(ExprCast { expr, ty, .. }) => {
            // Permit lossless widening `u64 as u128` (`UInt64.toNat`) and explicitly
            // range-guarded narrowing `u128 as u64` (`UInt64.ofNat`) after
            // `if x > u64::MAX as u128 { return None; }`.
            let target = parse_rust_type(ty)?;
            let src_ty = infer_expr_type(expr, env)?;
            match (&src_ty, &target) {
                (RustType::U64, RustType::U128) => {
                    let inner = translate_expr(expr, false, env)?;
                    Ok(format!("({inner}).toNat"))
                }
                (RustType::U128, RustType::U64) => {
                    let Some(ident) = extract_single_ident(expr) else {
                        bail!(
                            "narrowing cast `as u64` is only permitted on a local guarded by `if x > u64::MAX as u128 {{ return None; }}`"
                        );
                    };
                    ensure!(
                        env.u64_bounded_u128s.contains(&ident),
                        "unguarded narrowing cast `{ident} as u64` is forbidden; guard with `if {ident} > u64::MAX as u128 {{ return None; }}`"
                    );
                    let inner = translate_expr(expr, false, env)?;
                    Ok(format!("UInt64.ofNat ({inner})"))
                }
                _ => bail!(
                    "unsupported cast from {:?} to `as {}` (only `u64 as u128` and range-guarded `u128 as u64` are supported)",
                    src_ty,
                    render_lean_type(&target)
                ),
            }
        }
        Expr::MethodCall(ExprMethodCall {
            receiver,
            method,
            args,
            ..
        }) => {
            let m = method.to_string();
            let recv_ty = infer_expr_type(receiver, env)?;
            let recv = translate_expr(receiver, false, env)?;
            let arg_tys: Vec<RustType> = args
                .iter()
                .map(|a| infer_expr_type(a, env))
                .collect::<Result<Vec<_>>>()?;
            let arg_list: Vec<String> = args
                .iter()
                .map(|a| translate_expr(a, false, env))
                .collect::<Result<Vec<_>>>()?;
            match (m.as_str(), &recv_ty, arg_list.as_slice(), arg_tys.as_slice()) {
                ("checked_add", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64CheckedAdd ({recv}) ({arg})"))
                }
                ("checked_sub", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64CheckedSub ({recv}) ({arg})"))
                }
                ("checked_mul", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64CheckedMul ({recv}) ({arg})"))
                }
                ("checked_div", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64CheckedDiv ({recv}) ({arg})"))
                }
                ("checked_add", RustType::U128, [arg], [RustType::U128]) => {
                    Ok(format!("u128CheckedAdd ({recv}) ({arg})"))
                }
                ("checked_sub", RustType::U128, [arg], [RustType::U128]) => {
                    Ok(format!("u128CheckedSub ({recv}) ({arg})"))
                }
                ("checked_mul", RustType::U128, [arg], [RustType::U128]) => {
                    Ok(format!("u128CheckedMul ({recv}) ({arg})"))
                }
                ("checked_div", RustType::U128, [arg], [RustType::U128]) => {
                    Ok(format!("u128CheckedDiv ({recv}) ({arg})"))
                }
                ("saturating_add", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64SaturatingAdd ({recv}) ({arg})"))
                }
                ("saturating_sub", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64SaturatingSub ({recv}) ({arg})"))
                }
                ("min", RustType::U64, [arg], [RustType::U64]) => {
                    Ok(format!("u64Min ({recv}) ({arg})"))
                }
                ("ok", RustType::Option(_), [], []) => {
                    // Only `u64::try_from(quot).ok()` is translated via Expr::Call receiver.
                    Ok(recv)
                }
                _ => bail!(
                    "unsupported or type-mismatched method call `{m}` on receiver type {:?} with arg types {:?}",
                    recv_ty,
                    arg_tys
                ),
            }
        }
        Expr::Call(ExprCall { func, args, .. }) => {
            let f = match func.as_ref() {
                Expr::Path(ep) => ep
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::"),
                _ => bail!("unsupported call target in protocol-math"),
            };
            let arg_list: Vec<String> = args
                .iter()
                .map(|a| translate_expr(a, false, env))
                .collect::<Result<Vec<_>>>()?;
            match (f.as_str(), arg_list.as_slice()) {
                ("Some", [inner]) => Ok(format!("some ({inner})")),
                ("u64::try_from", [inner]) => {
                    let arg_ty = infer_expr_type(&args[0], env)?;
                    ensure!(
                        arg_ty == RustType::U128,
                        "`u64::try_from` expects a `u128` argument, got {:?}",
                        arg_ty
                    );
                    Ok(format!("u128ToU64 ({inner})"))
                }
                (fn_name, vals) => {
                    if vals.is_empty() {
                        Ok(fn_name.to_owned())
                    } else {
                        let rendered_args = vals
                            .iter()
                            .map(|v| format!("({v})"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        Ok(format!("({fn_name} {rendered_args})"))
                    }
                }
            }
        }
        Expr::Try(ExprTry { expr, .. }) => {
            ensure!(
                in_option_do,
                "`?` operator is only supported inside Option-returning functions"
            );
            translate_expr(expr, false, env)
        }
        Expr::Struct(ExprStruct {
            path, fields, rest, ..
        }) => {
            ensure!(rest.is_none(), "struct update syntax `..` is not supported");
            let ty_name = path
                .segments
                .last()
                .ok_or_else(|| anyhow!("empty struct path"))?
                .ident
                .to_string();
            let mut rendered_fields = Vec::with_capacity(fields.len());
            for f in fields {
                let fname = match &f.member {
                    syn::Member::Named(id) => id.to_string(),
                    syn::Member::Unnamed(_) => bail!("tuple structs are not supported"),
                };
                let fval = translate_expr(&f.expr, false, env)?;
                rendered_fields.push(format!("{fname} := {fval}"));
            }
            Ok(format!(
                "({{ {} }} : {ty_name})",
                rendered_fields.join(", ")
            ))
        }
        Expr::Return(ExprReturn { expr, .. }) => {
            let inner = expr
                .as_deref()
                .ok_or_else(|| anyhow!("bare `return;` is not supported"))?;
            translate_expr(inner, false, env)
        }
        Expr::If(ExprIf {
            cond,
            then_branch,
            else_branch,
            ..
        }) => {
            let c = translate_expr(cond, false, env)?;
            let t = translate_block(then_branch, in_option_do, 2, env)?;
            let Some((_, else_expr)) = else_branch else {
                bail!("if-expression without else is only supported as a statement guard");
            };
            let e = match else_expr.as_ref() {
                Expr::Block(ExprBlock { block, .. }) => {
                    translate_block(block, in_option_do, 2, env)?
                }
                other => translate_expr(other, in_option_do, env)?,
            };
            Ok(format!("if {c} then\n{t}\n  else\n{e}"))
        }
        Expr::Match(ExprMatch { expr, arms, .. }) => {
            let scrutinee = translate_expr(expr, false, env)?;
            let mut out = format!("match {scrutinee} with");
            for arm in arms {
                ensure!(arm.guard.is_none(), "match guards are not supported");
                let pat = translate_pat(&arm.pat)?;
                let body = match arm.body.as_ref() {
                    Expr::Block(ExprBlock { block, .. }) => {
                        translate_block(block, in_option_do, 4, env)?
                    }
                    other => format!("    {}", translate_expr(other, in_option_do, env)?),
                };
                out.push_str(&format!("\n  | {pat} =>\n{body}"));
            }
            Ok(out)
        }
        Expr::Block(ExprBlock { block, .. }) => translate_block(block, in_option_do, 2, env),
        Expr::Unsafe(_) => bail!("`unsafe` expressions are strictly forbidden in protocol-math"),
        _ => bail!("unsupported expression in protocol-math"),
    }
}

fn translate_pat(pat: &Pat) -> Result<String> {
    match pat {
        Pat::Path(pp) => {
            let segs: Vec<String> = pp
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            match segs.as_slice() {
                [enum_ty, variant] => Ok(format!("{enum_ty}.{variant}")),
                [single] => Ok(single.clone()),
                other => bail!("unsupported pattern path: {:?}", other),
            }
        }
        Pat::Or(po) => {
            let cases: Vec<String> = po
                .cases
                .iter()
                .map(translate_pat)
                .collect::<Result<Vec<_>>>()?;
            Ok(cases.join(" | "))
        }
        Pat::Wild(_) => Ok("_".to_owned()),
        _ => bail!("unsupported match pattern in protocol-math"),
    }
}

fn translate_stmts(
    stmts: &[Stmt],
    in_option_do: bool,
    indent: usize,
    env: &TypeEnv,
) -> Result<String> {
    let pad = " ".repeat(indent);
    if stmts.is_empty() {
        bail!("empty block in protocol-math");
    }
    let first = &stmts[0];
    let rest = &stmts[1..];
    match first {
        Stmt::Local(local) => {
            let init = local
                .init
                .as_ref()
                .ok_or_else(|| anyhow!("uninitialized let binding not supported"))?;
            ensure!(init.diverge.is_none(), "let-else is not supported");
            let (name, bound_ty) =
                extract_local_binding_name_and_type(&local.pat, &init.expr, env)?;
            ensure!(
                !rest.is_empty(),
                "let binding `{name}` cannot be final statement"
            );
            let next_env = env.with_local(name.clone(), bound_ty);
            let tail = translate_stmts(rest, in_option_do, indent, &next_env)?;
            match init.expr.as_ref() {
                Expr::Try(ExprTry { expr, .. }) => {
                    ensure!(
                        in_option_do,
                        "`?` binding only valid in Option-returning function"
                    );
                    let rhs = translate_expr(expr, false, env)?;
                    Ok(format!(
                        "{pad}match {rhs} with\n{pad}| none => none\n{pad}| some {name} =>\n{tail}"
                    ))
                }
                other => {
                    let rhs = translate_expr(other, false, env)?;
                    Ok(format!("{pad}let {name} := {rhs}\n{tail}"))
                }
            }
        }
        Stmt::Expr(
            Expr::If(ExprIf {
                cond,
                then_branch,
                else_branch: None,
                ..
            }),
            _,
        ) => {
            // Early-return guard: `if cond { return expr; } rest...`
            ensure!(
                !rest.is_empty(),
                "guard `if` without else must be followed by remaining statements"
            );
            let c = translate_expr(cond, false, env)?;
            let then_body = translate_block(then_branch, in_option_do, indent + 2, env)?;
            let else_env = extract_u64_max_upper_bound_guard(cond, then_branch, env)
                .map(|bounded| env.with_u64_bounded_u128(bounded));
            let else_body = translate_stmts(
                rest,
                in_option_do,
                indent + 2,
                else_env.as_ref().unwrap_or(env),
            )?;
            Ok(format!(
                "{pad}if {c} then\n{then_body}\n{pad}else\n{else_body}"
            ))
        }
        Stmt::Expr(expr, _) => {
            ensure!(
                rest.is_empty(),
                "non-final bare expression statements are not supported"
            );
            let rendered = translate_expr(expr, in_option_do, env)?;
            let indented = rendered
                .lines()
                .map(|line| format!("{pad}{line}"))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(indented)
        }
        _ => bail!("unsupported statement in protocol-math"),
    }
}

fn translate_block(
    block: &Block,
    in_option_do: bool,
    indent: usize,
    env: &TypeEnv,
) -> Result<String> {
    translate_stmts(&block.stmts, in_option_do, indent, env)
}

fn extract_struct(s: &ItemStruct) -> Result<String> {
    ensure!(
        s.generics.params.is_empty(),
        "generic structs are not supported in protocol-math"
    );
    let mut out = format!("structure {} where\n", s.ident);
    match &s.fields {
        syn::Fields::Named(named) => {
            for f in &named.named {
                let fname = f
                    .ident
                    .as_ref()
                    .ok_or_else(|| anyhow!("unnamed struct field"))?;
                let fty = translate_type(&f.ty)?;
                out.push_str(&format!("  {fname} : {fty}\n"));
            }
        }
        _ => bail!("only named-field structs are supported in protocol-math"),
    }
    out.push_str("  deriving Repr, DecidableEq\n");
    Ok(out)
}

fn extract_enum(e: &ItemEnum) -> Result<String> {
    ensure!(
        e.generics.params.is_empty(),
        "generic enums are not supported in protocol-math"
    );
    let mut out = format!("inductive {} : Type where\n", e.ident);
    for v in &e.variants {
        ensure!(
            matches!(v.fields, syn::Fields::Unit),
            "only unit enum variants are supported in protocol-math"
        );
        out.push_str(&format!("  | {} : {}\n", v.ident, e.ident));
    }
    out.push_str("  deriving Repr, DecidableEq\n");
    Ok(out)
}

fn extract_const(c: &ItemConst, env: &TypeEnv) -> Result<String> {
    let ty = translate_type(&c.ty)?;
    let val = translate_expr(&c.expr, false, env)?;
    Ok(format!("def {} : {} := {}\n", c.ident, ty, val))
}

fn extract_fn(f: &ItemFn, base_env: &TypeEnv) -> Result<String> {
    ensure!(
        f.sig.unsafety.is_none(),
        "`unsafe fn` is strictly forbidden in protocol-math"
    );
    ensure!(
        f.sig.generics.params.is_empty(),
        "generic fns are not supported in protocol-math"
    );
    let mut params = Vec::new();
    let mut fn_env = base_env.clone();
    for arg in &f.sig.inputs {
        match arg {
            FnArg::Typed(pt) => {
                let pname = match pt.pat.as_ref() {
                    Pat::Ident(pi) => pi.ident.to_string(),
                    _ => bail!("unsupported fn param pattern in protocol-math"),
                };
                let parsed_ty = parse_rust_type(&pt.ty)?;
                let pty = render_lean_type(&parsed_ty);
                fn_env.locals.insert(pname.clone(), parsed_ty);
                params.push(format!("({pname} : {pty})"));
            }
            FnArg::Receiver(_) => bail!("method receivers are not supported in protocol-math"),
        }
    }
    let ret_ty = render_lean_type(&parse_return_type(&f.sig.output)?);
    let in_opt = is_option_return(&f.sig.output)?;
    let body = translate_block(&f.block, in_opt, 2, &fn_env)?;
    Ok(format!(
        "def {} {} : {} :=\n{}\n",
        f.sig.ident,
        params.join(" "),
        ret_ty,
        body
    ))
}

fn collect_type_env(file: &syn::File) -> Result<TypeEnv> {
    let mut env = TypeEnv::default();
    for item in &file.items {
        match item {
            Item::Const(c) if is_pub(&c.vis) => {
                env.consts
                    .insert(c.ident.to_string(), parse_rust_type(&c.ty)?);
            }
            Item::Struct(s) if is_pub(&s.vis) => {
                let mut fields = BTreeMap::new();
                if let syn::Fields::Named(named) = &s.fields {
                    for f in &named.named {
                        let fname = f
                            .ident
                            .as_ref()
                            .ok_or_else(|| anyhow!("unnamed struct field"))?;
                        fields.insert(fname.to_string(), parse_rust_type(&f.ty)?);
                    }
                }
                env.struct_fields.insert(s.ident.to_string(), fields);
            }
            Item::Fn(f) if is_pub(&f.vis) => {
                env.fn_returns
                    .insert(f.sig.ident.to_string(), parse_return_type(&f.sig.output)?);
            }
            _ => {}
        }
    }
    Ok(env)
}

fn extract_rust_source_to_lean_internal(
    rust_source: &str,
    require_protocol_math_exports: bool,
) -> Result<String> {
    let file = syn::parse_file(rust_source).context("failed parsing protocol-math Rust AST")?;
    let source_sha = sha256_hex(rust_source.as_bytes());
    let base_env = collect_type_env(&file)?;

    let mut out = String::new();
    out.push_str(
        "/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

/-!
# Mechanically Extracted Rust Settlement Core (`crates/protocol-math/src/lib.rs`, V4)

DO NOT EDIT BY HAND.
Generated deterministically by `cargo xtask extract-protocol-math-lean` directly
from the parsed Rust AST (`syn`) of `crates/protocol-math/src/lib.rs`.
Source SHA-256: `",
    );
    out.push_str(&source_sha);
    out.push_str(
        "`

Models exact Rust `u64` (`0 .. 2^64 - 1`) and `u128` (`0 .. 2^128 - 1`) checked/saturating
arithmetic semantics (`Option UInt64` for overflow/underflow/div-by-zero rejection),
including live-contract-aligned V2 payout (`compute_task_payout_v2`), 9-outcome
cross-chain leg settlement (`compute_xleg_split_v2`), `available >= outstanding`
rejection in `compute_mark_default` (`LOW-03`), and explicit `u64::MAX`-guarded
`mul_div_u64` (aligned with zero-axiom Charon + Aeneas extraction), inside
`namespace ProtocolMathV4` so frozen `Defs.V1`, `Defs.V2`, and `Defs.V3` remain
immutable and collision-free.
-/

namespace ProtocolMathV4

/-- Exact `2^64` modulus matching Rust `u64::MAX + 1`. -/
def U64_MOD : Nat := 18446744073709551616

/-- Exact `2^128` modulus matching Rust `u128::MAX + 1`. -/
def U128_MOD : Nat := 340282366920938463463374607431768211456

/-- Rust `u64::checked_add`. -/
def u64CheckedAdd (a b : UInt64) : Option UInt64 :=
  if a.toNat + b.toNat < U64_MOD then some (a + b) else none

/-- Rust `u64::checked_sub`. -/
def u64CheckedSub (a b : UInt64) : Option UInt64 :=
  if b.toNat ≤ a.toNat then some (a - b) else none

/-- Rust `u64::checked_mul`. -/
def u64CheckedMul (a b : UInt64) : Option UInt64 :=
  if a.toNat * b.toNat < U64_MOD then some (a * b) else none

/-- Rust `u64::checked_div`. -/
def u64CheckedDiv (a b : UInt64) : Option UInt64 :=
  if b.toNat = 0 then none else some (a / b)

/-- Rust `u64::saturating_add`. -/
def u64SaturatingAdd (a b : UInt64) : UInt64 :=
  if a.toNat + b.toNat < U64_MOD then a + b else UInt64.ofNat (U64_MOD - 1)

/-- Rust `u64::saturating_sub`. -/
def u64SaturatingSub (a b : UInt64) : UInt64 :=
  if b.toNat ≤ a.toNat then a - b else (0 : UInt64)

/-- Rust `Ord::min` on `u64`. -/
def u64Min (a b : UInt64) : UInt64 :=
  if a.toNat ≤ b.toNat then a else b

/-- Rust `u128::checked_add` (modeled in `Nat` with exact `2^128` ceiling). -/
def u128CheckedAdd (a b : Nat) : Option Nat :=
  if a + b < U128_MOD then some (a + b) else none

/-- Rust `u128::checked_sub`. -/
def u128CheckedSub (a b : Nat) : Option Nat :=
  if b ≤ a then some (a - b) else none

/-- Rust `u128::checked_mul` (modeled in `Nat` with exact `2^128` ceiling). -/
def u128CheckedMul (a b : Nat) : Option Nat :=
  if a * b < U128_MOD then some (a * b) else none

/-- Rust `u128::checked_div`. -/
def u128CheckedDiv (a b : Nat) : Option Nat :=
  if b = 0 then none else some (a / b)

/-- Rust `u64::try_from(x: u128).ok()`. -/
def u128ToU64 (x : Nat) : Option UInt64 :=
  if x < U64_MOD then some (UInt64.ofNat x) else none

",
    );

    // Emit constants, types, and helper functions in topological order so `mul_div_u64`
    // is defined before callers in Lean 4 (Lean requires declaration-before-use).
    let mut consts = Vec::new();
    let mut types = Vec::new();
    let mut helpers = Vec::new();
    let mut fns = Vec::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

    for item in &file.items {
        match item {
            Item::Const(c) if is_pub(&c.vis) => {
                seen_names.insert(c.ident.to_string());
                consts.push(extract_const(c, &base_env)?);
            }
            Item::Struct(s) if is_pub(&s.vis) => {
                seen_names.insert(s.ident.to_string());
                types.push(extract_struct(s)?);
            }
            Item::Enum(e) if is_pub(&e.vis) => {
                seen_names.insert(e.ident.to_string());
                types.push(extract_enum(e)?);
            }
            Item::Fn(f) if is_pub(&f.vis) => {
                let name = f.sig.ident.to_string();
                seen_names.insert(name.clone());
                let rendered = extract_fn(f, &base_env)?;
                if name == "mul_div_u64" {
                    helpers.push(rendered);
                } else {
                    fns.push(rendered);
                }
            }
            Item::Mod(m) => {
                // Allow only `#[cfg(test)]` / `#[cfg(kani)]` submodules, or a private wrapper
                // module whose items are all `#[cfg(test)]` / `#[cfg(kani)]` (used to scope
                // `#[allow(unexpected_cfgs)]` strictly around `#[cfg(kani)]` harnesses).
                let all_inner_cfg_only = !is_pub(&m.vis)
                    && m.content.as_ref().is_some_and(|(_, items)| {
                        !items.is_empty()
                            && items.iter().all(|inner| match inner {
                                Item::Mod(inner_mod) => {
                                    is_allowed_non_prod_cfg_mod(&inner_mod.attrs)
                                }
                                _ => false,
                            })
                    });
                ensure!(
                    is_allowed_non_prod_cfg_mod(&m.attrs) || all_inner_cfg_only,
                    "unexpected non-test/non-kani submodule `{}` in protocol-math",
                    m.ident
                );
            }
            _ => {}
        }
    }

    if require_protocol_math_exports {
        ensure!(
            seen_names.contains("compute_route_and_recoup")
                && seen_names.contains("compute_mark_default")
                && seen_names.contains("compute_task_payout")
                && seen_names.contains("compute_task_payout_v2")
                && seen_names.contains("compute_xleg_split")
                && seen_names.contains("compute_xleg_split_v2")
                && seen_names.contains("mul_div_u64"),
            "protocol-math missing required public settlement functions"
        );
    }

    for block in consts.into_iter().chain(types).chain(helpers).chain(fns) {
        out.push_str(&block);
        out.push('\n');
    }

    if require_protocol_math_exports {
        // Emit differential `#guard` assertions mirroring `crates/protocol-math`'s Rust unit tests.
        out.push_str(
            "-- Differential #guard sanity checks mirroring `crates/protocol-math` Rust unit tests.\n\
#guard mul_div_u64 1 1 0 = none\n\
#guard mul_div_u64 18446744073709551615 2 2 = some 18446744073709551615\n\
#guard mul_div_u64 18446744073709551615 2 1 = none\n\
#guard compute_route_and_recoup 6624280 1224280 2600000 0 =\n\
  some { to_backer := 2600000, to_recipient := 2800000, new_recouped := 2600000, remaining_balance := 1224280 }\n\
#guard compute_route_and_recoup 2000000 1224280 100 101 = none\n\
#guard compute_mark_default 1224280 1224280 2600000 2600000 = none\n\
#guard compute_mark_default 6624280 1224280 2600000 1000000 = none\n\
#guard compute_mark_default 1824280 1224280 2600000 1000000 =\n\
  some { to_backer := 600000, to_recipient := 0, new_recouped := 1600000, remaining_balance := 1224280 }\n\
#guard compute_task_payout 10000000 1000000 700000 1000000 1000 =\n\
  some { payment_amount := 9000000, fee_amount := 1000000, client_refund := 0 }\n\
#guard compute_task_payout 10000000 699999 700000 1000000 1000 =\n\
  some { payment_amount := 0, fee_amount := 0, client_refund := 10000000 }\n\
#guard compute_task_payout 1000 5 0 10 1001 = none\n\
#guard compute_task_payout_v2 1000000 1000000 200000 2500 =\n\
  some { payment_amount := 750000, fee_amount := 250000, client_refund := 0 }\n\
#guard compute_task_payout_v2 1000000 600000 200000 1000 =\n\
  some { payment_amount := 450000, fee_amount := 50000, client_refund := 500000 }\n\
#guard compute_task_payout_v2 1000000 200000 200000 1000 =\n\
  some { payment_amount := 0, fee_amount := 0, client_refund := 1000000 }\n\
#guard compute_task_payout_v2 1000000 1000000 1000000 1000 =\n\
  some { payment_amount := 0, fee_amount := 0, client_refund := 1000000 }\n\
#guard compute_task_payout_v2 1000000 500000 200000 2501 = none\n\
#guard compute_xleg_split 1000000 900000 1000 true XOutcome.P1Wins =\n\
  some { to_player := 1900000, to_fee := 0, to_prize := 0, to_pool_reimburse := 0, tranche_released := 0 }\n\
#guard compute_xleg_split 18446744073709551615 1 1000 true XOutcome.P1Wins = none\n\
#guard compute_xleg_split_v2 50000000 40000000 5000 true XOutcomeKind.HeteroP1Wins =\n\
  some { to_player := 90000000, to_treasury := 0, to_prize := 0, to_pool_reimburse := 0, tranche_released := 0 }\n\
#guard compute_xleg_split_v2 50000000 40000000 5000 true XOutcomeKind.HeteroP2Wins =\n\
  some { to_player := 0, to_treasury := 0, to_prize := 0, to_pool_reimburse := 50000000, tranche_released := 40000000 }\n\
#guard compute_xleg_split_v2 1000001 7000000 5000 true XOutcomeKind.HomogP1Correct =\n\
  some { to_player := 500000, to_treasury := 250000, to_prize := 250001, to_pool_reimburse := 0, tranche_released := 7000000 }\n\
#guard compute_xleg_split_v2 1 1 1999 true XOutcomeKind.HomogBothCorrect = none\n\
#guard compute_xleg_split_v2 1 1 8001 true XOutcomeKind.HomogBothCorrect = none\n\
#guard compute_xleg_split_v2 18446744073709551615 1 5000 true XOutcomeKind.HeteroP1Wins = none\n",
        );
    }

    out.push_str("\nend ProtocolMathV4\n");
    Ok(out)
}

/// Mechanically extract `crates/protocol-math/src/lib.rs` source bytes into a
/// self-contained Lean 4 (`v4.33.0-rc2`) `Defs/V4.lean` module.
pub fn extract_rust_source_to_lean(rust_source: &str) -> Result<String> {
    extract_rust_source_to_lean_internal(rust_source, true)
}

pub fn run_extract_protocol_math_lean(repo_root: &Path, check_only: bool) -> Result<()> {
    // Always verify frozen V1.lean, V2.lean, and V3.lean remain untouched.
    for (label, rel_path, expected_sha) in [
        (
            "V1",
            PROTOCOL_MATH_V1_REL_LEAN,
            PROTOCOL_MATH_V1_FROZEN_SHA256,
        ),
        (
            "V2",
            PROTOCOL_MATH_V2_REL_LEAN,
            PROTOCOL_MATH_V2_FROZEN_SHA256,
        ),
        (
            "V3",
            PROTOCOL_MATH_V3_REL_LEAN,
            PROTOCOL_MATH_V3_FROZEN_SHA256,
        ),
    ] {
        let frozen_path = repo_root.join(rel_path);
        let frozen_bytes = fs::read(&frozen_path).with_context(|| {
            format!("missing frozen {label} Lean file {}", frozen_path.display())
        })?;
        let actual_sha = sha256_hex(&frozen_bytes);
        ensure!(
            actual_sha == expected_sha,
            "frozen {} was mutated! expected sha256:{}, got sha256:{}",
            rel_path,
            expected_sha,
            actual_sha
        );
    }

    let rs_path = repo_root.join(PROTOCOL_MATH_REL_RS);
    let lean_path = repo_root.join(PROTOCOL_MATH_REL_LEAN);
    let rust_source = fs::read_to_string(&rs_path)
        .with_context(|| format!("failed reading {}", rs_path.display()))?;
    let generated = extract_rust_source_to_lean(&rust_source)?;

    if check_only {
        let on_disk = fs::read_to_string(&lean_path).with_context(|| {
            format!(
                "missing extracted Lean file {} (run `cargo run --locked -p xtask -- extract-protocol-math-lean`)",
                lean_path.display()
            )
        })?;
        ensure!(
            on_disk == generated,
            "extracted Lean module {} drifted from {}; re-run `cargo run --locked -p xtask -- extract-protocol-math-lean`",
            lean_path.display(),
            rs_path.display()
        );
        println!(
            "OK: {} matches Rust AST extraction of {} byte-for-byte (frozen V1 & V2 verified)",
            PROTOCOL_MATH_REL_LEAN, PROTOCOL_MATH_REL_RS
        );
        return Ok(());
    }

    if let Some(parent) = lean_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating {}", parent.display()))?;
    }
    fs::write(&lean_path, &generated)
        .with_context(|| format!("failed writing {}", lean_path.display()))?;
    println!(
        "Extracted {} -> {} ({} bytes; frozen V1 & V2 untouched)",
        PROTOCOL_MATH_REL_RS,
        PROTOCOL_MATH_REL_LEAN,
        generated.len()
    );
    Ok(())
}

/// Verify that all three live Solana Anchor programs (`shillbot`,
/// `coordination-game`, `extension-credit`) depend on `crates/protocol-math`
/// and directly invoke the mechanically extracted settlement functions
/// (`compute_task_payout_v2`, `compute_xleg_split_v2`,
/// `compute_route_and_recoup`, `compute_mark_default`), preventing shadow-crate
/// drift between Lean-verified specs and deployed on-chain programs.
pub fn run_check_protocol_math_wiring(repo_root: &Path) -> Result<()> {
    let required_manifests = [
        ("programs/shillbot/Cargo.toml", "protocol-math"),
        ("programs/coordination-game/Cargo.toml", "protocol-math"),
        ("programs/extension-credit/Cargo.toml", "protocol-math"),
    ];
    for (rel_path, needle) in required_manifests {
        let path = repo_root.join(rel_path);
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        ensure!(
            content.contains(needle),
            "{rel_path} must depend on `{needle}` (no shadow-crate drift)"
        );
    }

    let required_callsites = [
        (
            "programs/shillbot/src/scoring.rs",
            "protocol_math::compute_task_payout_v2(",
        ),
        (
            "programs/coordination-game/src/payoff.rs",
            "protocol_math::compute_xleg_split_v2(",
        ),
        (
            "programs/extension-credit/src/instructions/route_and_recoup.rs",
            "protocol_math::compute_route_and_recoup(",
        ),
        (
            "programs/extension-credit/src/instructions/mark_default.rs",
            "protocol_math::compute_mark_default(",
        ),
    ];
    for (rel_path, callsite) in required_callsites {
        let path = repo_root.join(rel_path);
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        ensure!(
            content.contains(callsite),
            "{rel_path} must delegate directly to `{callsite}`"
        );
    }
    println!(
        "OK: shillbot, coordination-game, and extension-credit are wired directly to protocol-math"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn extractor_detects_single_operator_mutation_and_rejects_unsafe_or_unchecked_math() {
        let root = workspace_root();
        let rs_source = fs::read_to_string(root.join(PROTOCOL_MATH_REL_RS)).unwrap();
        let clean = extract_rust_source_to_lean(&rs_source).unwrap();

        // Single constant mutation changes extracted output & source hash.
        let mutated = rs_source.replace("1_000;", "1_001;");
        assert_ne!(rs_source, mutated);
        let mutated_lean = extract_rust_source_to_lean(&mutated).unwrap();
        assert_ne!(clean, mutated_lean);

        // Unchecked `+` arithmetic MUST fail extraction closed.
        let unchecked = rs_source.replace(
            "recouped_lamports.checked_add(to_backer)?",
            "recouped_lamports + to_backer",
        );
        assert!(extract_rust_source_to_lean(&unchecked).is_err());

        // `unsafe fn` MUST fail extraction closed.
        let unsafe_fn = rs_source.replace("pub fn mul_div_u64", "pub unsafe fn mul_div_u64");
        assert!(extract_rust_source_to_lean(&unsafe_fn).is_err());
    }

    #[test]
    fn parenthesized_u64_never_widens_to_u128_while_explicit_cast_widens() {
        let snippet = r#"
pub fn mul_paren_u64(a: u64, b: u64) -> Option<u64> {
    (a).checked_mul(b)
}

pub fn div_nested_paren_u64(a: u64, b: u64) -> Option<u64> {
    (((a))).checked_div(b)
}

pub fn u64_named_prod_stays_u64(a: u64, b: u64) -> Option<u64> {
    let prod = a.checked_add(1)?;
    prod.checked_mul(b)
}

pub fn mul_div_cast_u128(a: u64, b: u64) -> Option<u64> {
    let numerator = (a as u128).checked_mul(b as u128)?;
    let quot = numerator.checked_div(10_000u128)?;
    u64::try_from(quot).ok()
}
"#;
        let lean = extract_rust_source_to_lean_internal(snippet, false).unwrap();

        let fn_body = |name: &str| -> String {
            let marker = format!("def {name} ");
            let start = lean.find(&marker).expect("missing extracted def");
            let tail = &lean[start..];
            let end = tail.find("\n\n").unwrap_or(tail.len());
            tail[..end].to_owned()
        };

        let mul_paren = fn_body("mul_paren_u64");
        assert!(
            mul_paren.contains("u64CheckedMul"),
            "expected u64CheckedMul in:\n{mul_paren}"
        );
        assert!(
            !mul_paren.contains("u128CheckedMul"),
            "parenthesized u64 must NEVER silently widen to u128CheckedMul:\n{mul_paren}"
        );

        let div_nested = fn_body("div_nested_paren_u64");
        assert!(
            div_nested.contains("u64CheckedDiv"),
            "expected u64CheckedDiv in:\n{div_nested}"
        );
        assert!(
            !div_nested.contains("u128CheckedDiv"),
            "nested parenthesized u64 must NEVER silently widen to u128CheckedDiv:\n{div_nested}"
        );

        let prod_u64 = fn_body("u64_named_prod_stays_u64");
        assert!(
            prod_u64.contains("u64CheckedMul"),
            "u64 local named `prod` must use u64CheckedMul:\n{prod_u64}"
        );
        assert!(
            !prod_u64.contains("u128CheckedMul"),
            "u64 local named `prod` must NEVER widen to u128CheckedMul:\n{prod_u64}"
        );

        let cast_u128 = fn_body("mul_div_cast_u128");
        assert!(
            cast_u128.contains("u128CheckedMul"),
            "explicit `(a as u128).checked_mul(b as u128)` must use u128CheckedMul:\n{cast_u128}"
        );
        assert!(
            cast_u128.contains("u128CheckedDiv"),
            "u128 local `numerator.checked_div(10_000u128)` must use u128CheckedDiv:\n{cast_u128}"
        );

        // Mixed u128 receiver + u64 arg MUST fail extraction closed.
        let mismatched = r#"
pub fn bad_mix(a: u64, b: u64) -> Option<u128> {
    (a as u128).checked_mul(b)
}
"#;
        assert!(extract_rust_source_to_lean_internal(mismatched, false).is_err());
    }

    #[test]
    fn guarded_narrowing_cast_requires_explicit_u64_max_guard() {
        let guarded = r#"
pub fn safe_narrow(a: u64, b: u64) -> Option<u64> {
    let quot = (a as u128).checked_mul(b as u128)?;
    if quot > u64::MAX as u128 {
        return None;
    }
    Some(quot as u64)
}
"#;
        let lean = extract_rust_source_to_lean_internal(guarded, false).unwrap();
        assert!(lean.contains("(quot > ((18446744073709551615 : UInt64)).toNat)"));
        assert!(lean.contains("some (UInt64.ofNat (quot))"));

        // Unguarded narrowing cast MUST fail extraction closed.
        let unguarded = r#"
pub fn bad_narrow(a: u64, b: u64) -> Option<u64> {
    let quot = (a as u128).checked_mul(b as u128)?;
    Some(quot as u64)
}
"#;
        assert!(extract_rust_source_to_lean_internal(unguarded, false).is_err());
    }

    #[test]
    fn checked_in_protocol_math_lean_matches_rust_ast_extraction_byte_for_byte() {
        let root = workspace_root();
        run_extract_protocol_math_lean(&root, true).unwrap();
    }
}
