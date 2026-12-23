//! Structural and typing validation for Kyro IR.
//!
//! The lowering must produce IR that passes this validator; `validate` is
//! called on every module in tests and can be reused before code generation.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use kyro_diagnostics::{Diagnostic, Span};
use kyro_interpreter::ValueType;

use crate::{BlockId, Function, Instruction, Module, SlotId, Terminator, ValueId};

/// Validate every function in the module.
pub fn validate(module: &Module) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut signatures: HashMap<String, (Vec<ValueType>, Vec<ValueType>)> = HashMap::new();
    signatures.insert("print".to_string(), (vec![], vec![ValueType::Unit]));
    // Lowering-internal: binds a static literal into owned memory.
    signatures.insert(
        "str_copy".to_string(),
        (vec![ValueType::Str], vec![ValueType::Str]),
    );
    // Lowering-internal: unique array-table handle (shallow copy).
    signatures.insert(
        "arr_copy".to_string(),
        (vec![ValueType::Array(0)], vec![ValueType::Array(0)]),
    );
    // `abs` is overloaded: the validator accepts Int or Float arguments and
    // derives the result from the argument type.
    signatures.insert("abs".to_string(), (vec![ValueType::Int], vec![ValueType::Int]));
    signatures.insert(
        "min".to_string(),
        (vec![ValueType::Int, ValueType::Int], vec![ValueType::Int]),
    );
    signatures.insert(
        "max".to_string(),
        (vec![ValueType::Int, ValueType::Int], vec![ValueType::Int]),
    );
    signatures.insert(
        "sqrt".to_string(),
        (vec![ValueType::Float], vec![ValueType::Float]),
    );
    signatures.insert(
        "floor".to_string(),
        (vec![ValueType::Float], vec![ValueType::Float]),
    );
    signatures.insert(
        "ceil".to_string(),
        (vec![ValueType::Float], vec![ValueType::Float]),
    );
    signatures.insert(
        "pow".to_string(),
        (vec![ValueType::Float, ValueType::Float], vec![ValueType::Float]),
    );
    signatures.insert(
        "round".to_string(),
        (vec![ValueType::Float], vec![ValueType::Float]),
    );
    signatures.insert("len".to_string(), (vec![ValueType::Str], vec![ValueType::Int]));
    signatures.insert("chr".to_string(), (vec![ValueType::Int], vec![ValueType::Char]));
    signatures.insert("char_at".to_string(), (vec![ValueType::Str, ValueType::Int], vec![ValueType::Char]));
    signatures.insert("code_at".to_string(), (vec![ValueType::Str, ValueType::Int], vec![ValueType::Int]));
    signatures.insert("to_int".to_string(), (vec![ValueType::Str], vec![ValueType::Int]));
    signatures.insert("to_float".to_string(), (vec![ValueType::Str], vec![ValueType::Float]));
    for (name, params, ret) in [
        ("upper", vec![ValueType::Str], ValueType::Str),
        ("lower", vec![ValueType::Str], ValueType::Str),
        ("trim", vec![ValueType::Str], ValueType::Str),
        ("trim_start", vec![ValueType::Str], ValueType::Str),
        ("trim_end", vec![ValueType::Str], ValueType::Str),
        (
            "contains",
            vec![ValueType::Str, ValueType::Str],
            ValueType::Bool,
        ),
        (
            "starts_with",
            vec![ValueType::Str, ValueType::Str],
            ValueType::Bool,
        ),
        (
            "ends_with",
            vec![ValueType::Str, ValueType::Str],
            ValueType::Bool,
        ),
        // Array(Str) is element code 3 (kyro_semantics::ARRAY_ELEMS).
        ("split", vec![ValueType::Str, ValueType::Str], ValueType::Array(3)),
        (
            "join",
            vec![ValueType::Array(3), ValueType::Str],
            ValueType::Str,
        ),
        ("find", vec![ValueType::Str, ValueType::Str], ValueType::Int),
        (
            "replace",
            vec![ValueType::Str, ValueType::Str, ValueType::Str],
            ValueType::Str,
        ),
        (
            "substring",
            vec![ValueType::Str, ValueType::Int, ValueType::Int],
            ValueType::Str,
        ),
        ("repeat", vec![ValueType::Str, ValueType::Int], ValueType::Str),
        (
            "pad_left",
            vec![ValueType::Str, ValueType::Int, ValueType::Str],
            ValueType::Str,
        ),
        (
            "pad_right",
            vec![ValueType::Str, ValueType::Int, ValueType::Str],
            ValueType::Str,
        ),
        // File I/O (M37): mirror the checker's rows (keep in sync with
        // kyro_semantics::BUILTINS).
        ("read_file", vec![ValueType::Str], ValueType::Str),
        (
            "write_file",
            vec![ValueType::Str, ValueType::Str],
            ValueType::Bool,
        ),
        (
            "append_file",
            vec![ValueType::Str, ValueType::Str],
            ValueType::Bool,
        ),
        ("file_exists", vec![ValueType::Str], ValueType::Bool),
        ("read_dir", vec![ValueType::Str], ValueType::Array(3)),
        ("env_get", vec![ValueType::Str], ValueType::Str),
        ("remove_file", vec![ValueType::Str], ValueType::Bool),
        // Time (M40): mirror the checker's rows.
        ("now_unix", vec![], ValueType::Int),
        ("now_ms", vec![], ValueType::Int),
        ("sleep_ms", vec![ValueType::Int], ValueType::Unit),
    ] {
        signatures.insert(name.to_string(), (params, vec![ret]));
    }
    for function in &module.functions {
        let params = function.params.iter().map(|p| p.ty).collect();
        signatures.insert(function.name.clone(), (params, function.rets.clone()));
    }
    // Extern declarations: host functions with no body. Their signatures
    // must register so calls to them validate like any other call.
    for extern_sig in &module.externs {
        signatures.insert(
            extern_sig.name.clone(),
            (extern_sig.params.clone(), extern_sig.rets.clone()),
        );
    }
    for function in &module.functions {
        validate_function(function, &signatures, &mut diagnostics);
    }
    diagnostics
}

fn validate_function(
    function: &Function,
    signatures: &HashMap<String, (Vec<ValueType>, Vec<ValueType>)>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let ctx = FnContext {
        function,
        signatures,
    };

    // Parameters must reference valid slots with matching types.
    for param in &function.params {
        match function.slots.get(param.slot.0) {
            Some(slot) => {
                if slot.ty != param.ty {
                    diagnostics.push(Diagnostic::error(
                        "E0701",
                        format!(
                            "parameter `{}` has type `{}` but its slot holds `{}`",
                            param.name,
                            param.ty.name(),
                            slot.ty.name()
                        ),
                        param.span,
                    ));
                }
            }
            None => diagnostics.push(Diagnostic::error(
                "E0702",
                format!("parameter `{}` references a missing slot", param.name),
                param.span,
            )),
        }
    }

    // Every block needs a terminator; every value must be typed; every
    // referenced id must exist; block arguments must not be reused values
    // defined in multiple predecessors (SSA is per-function linear ids here).
    let block_count = function.blocks.len();
    for (index, block) in function.blocks.iter().enumerate() {
        if block.terminator.is_none() {
            diagnostics.push(Diagnostic::error(
                "E0703",
                format!(
                    "block {} of `{}` has no terminator",
                    index, function.name
                ),
                function.name_span,
            ));
            continue;
        }
        for instruction in &block.instructions {
            validate_instruction(&ctx, instruction, diagnostics);
        }
        validate_terminator(&ctx, BlockId(index), block.terminator.as_ref().unwrap(), block_count, diagnostics);
    }
}

struct FnContext<'a> {
    function: &'a Function,
    signatures: &'a HashMap<String, (Vec<ValueType>, Vec<ValueType>)>,
}

impl FnContext<'_> {
    fn value_type(&self, value: ValueId) -> Option<ValueType> {
        self.function.value_types.get(value.0).copied()
    }

    fn slot_type(&self, slot: SlotId) -> Option<ValueType> {
        self.function.slots.get(slot.0).map(|s| s.ty)
    }
}

fn validate_instruction(
    ctx: &FnContext,
    instruction: &Instruction,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match instruction {
        Instruction::Const { target, value, span } => {
            check_value(ctx, *target, value.value_type(), span, diagnostics);
        }
        Instruction::Load { target, source, span } => match ctx.slot_type(*source) {
            Some(slot_ty) => check_value(ctx, *target, slot_ty, span, diagnostics),
            None => diagnostics.push(Diagnostic::error(
                "E0702",
                format!("load from missing slot {}", source.0),
                *span,
            )),
        },
        Instruction::Store { target, value, span } => {
            let slot_ty = ctx.slot_type(*target).unwrap_or(ValueType::Unit);
            let value_ty = ctx.value_type(*value).unwrap_or(ValueType::Unit);
            if slot_ty != value_ty {
                diagnostics.push(Diagnostic::error(
                    "E0705",
                    format!(
                        "cannot store `{}` into a slot of `{}`",
                        value_ty.name(),
                        slot_ty.name()
                    ),
                    *span,
                ));
            }
        }
        Instruction::Drop { value, ty, span } => {
            let value_ty = ctx.value_type(*value).unwrap_or(ValueType::Unit);
            if value_ty != *ty {
                diagnostics.push(Diagnostic::error(
                    "E0705",
                    format!(
                        "drop type `{}` does not match the value's `{}`",
                        ty.name(),
                        value_ty.name()
                    ),
                    *span,
                ));
            }
        }
        Instruction::Binary { target, op, lhs, rhs, span } => {
            let lhs_ty = ctx.value_type(*lhs).unwrap_or(ValueType::Unit);
            let rhs_ty = ctx.value_type(*rhs).unwrap_or(ValueType::Unit);
            use kyro_ast::BinaryOp::*;
            let ok = match op {
                Add | Sub | Mul | Div | Rem => match (lhs_ty, rhs_ty) {
                    (ValueType::Int, ValueType::Int)
                    | (ValueType::Float, ValueType::Float) => true,
                    // Concatenation: any String/Char pair yields String.
                    (ValueType::Str | ValueType::Char, ValueType::Str | ValueType::Char) => {
                        *op == Add
                    }
                    _ => false,
                },
                Eq | Ne | Lt | Le | Gt | Ge => lhs_ty == rhs_ty,
                And | Or => lhs_ty == ValueType::Bool && rhs_ty == ValueType::Bool,
            };
            if !ok {
                diagnostics.push(Diagnostic::error(
                    "E0706",
                    format!(
                        "invalid operand types `{}` and `{}` for `{}`",
                        lhs_ty.name(),
                        rhs_ty.name(),
                        op.symbol()
                    ),
                    *span,
                ));
            }
            let result = match op {
                Eq | Ne | Lt | Le | Gt | Ge | And | Or => ValueType::Bool,
                Add if matches!(lhs_ty, ValueType::Str | ValueType::Char) => ValueType::Str,
                _ => lhs_ty,
            };
            check_value(ctx, *target, result, span, diagnostics);
        }
        Instruction::Unary { target, op, operand, span } => {
            let operand_ty = ctx.value_type(*operand).unwrap_or(ValueType::Unit);
            let ok = match op {
                kyro_ast::UnaryOp::Neg => matches!(operand_ty, ValueType::Int | ValueType::Float),
                kyro_ast::UnaryOp::Not => operand_ty == ValueType::Bool,
            };
            if !ok {
                diagnostics.push(Diagnostic::error(
                    "E0706",
                    format!(
                        "invalid operand type `{}` for `{}`",
                        operand_ty.name(),
                        op.symbol()
                    ),
                    *span,
                ));
            }
            check_value(ctx, *target, operand_ty, span, diagnostics);
        }
        Instruction::Call { targets, callee, args, span } => {
            // Array builtins derive their types from the arguments (they
            // are element-generic; no static signature exists). `contains`
            // also exists on Strings (static signature) — route by the
            // first argument's type, not the name.
            let first_is_array = args
                .first()
                .and_then(|arg| ctx.value_type(*arg))
                .map(|ty| matches!(ty, ValueType::Array(_)))
                .unwrap_or(false);
            if (callee == "__arr_new"
                || callee == "push"
                || callee == "set"
                || callee == "__arr_get"
                || callee == "contains"
                || callee == "index_of"
                || callee == "reverse"
                || callee == "sum" || callee == "min" || callee == "max"
                || callee == "slice" || callee == "sort" || callee == "first"
                || callee == "last" || callee == "insert" || callee == "remove"
                || callee == "concat")
                && (callee == "__arr_new" || first_is_array)
            {
                validate_array_builtin(ctx, callee, targets, args, span, diagnostics);
                return;
            }
            // `len` on an array: result is Int, the array argument stays
            // unchecked (its static signature only covers the String form).
            if callee == "len"
                && args
                    .first()
                    .and_then(|arg| ctx.value_type(*arg))
                    .map(|ty| matches!(ty, ValueType::Array(_)))
                    .unwrap_or(false)
            {
                if args.len() != 1 {
                    diagnostics.push(Diagnostic::error(
                        "E0708",
                        format!("`len` expects 1 argument(s), found {}", args.len()),
                        *span,
                    ));
                }
                for target in targets {
                    check_value(ctx, *target, ValueType::Int, span, diagnostics);
                }
                return;
            }
            // `abs` on Float: the static signature covers the Int form only;
            // derive the result from the argument like lowering does.
            if callee == "abs"
                && args
                    .first()
                    .and_then(|arg| ctx.value_type(*arg))
                    .map(|ty| ty == ValueType::Float)
                    .unwrap_or(false)
            {
                for target in targets {
                    check_value(ctx, *target, ValueType::Float, span, diagnostics);
                }
                return;
            }
            // `arr_copy` accepts an array of any element type and returns
            // the same type (the static signature only covers Array<Int>).
            if callee == "arr_copy" {
                let arg_ty = args
                    .first()
                    .and_then(|arg| ctx.value_type(*arg))
                    .unwrap_or(ValueType::Array(0));
                if args.len() != 1 {
                    diagnostics.push(Diagnostic::error(
                        "E0708",
                        format!("`arr_copy` expects 1 argument(s), found {}", args.len()),
                        *span,
                    ));
                }
                for target in targets {
                    check_value(ctx, *target, arg_ty, span, diagnostics);
                }
                return;
            }
            match ctx.signatures.get(callee) {
                None => diagnostics.push(Diagnostic::error(
                    "E0707",
                    format!("call to unknown function `{callee}`"),
                    *span,
                )),
                Some((params, rets)) if callee != "print" => {
                    if args.len() != params.len() {
                        diagnostics.push(Diagnostic::error(
                            "E0708",
                            format!(
                                "`{callee}` expects {} argument(s), found {}",
                                params.len(),
                                args.len()
                            ),
                            *span,
                        ));
                    } else {
                        for (arg, param_ty) in args.iter().zip(params) {
                            let arg_ty = ctx.value_type(*arg).unwrap_or(ValueType::Unit);
                            if arg_ty != *param_ty {
                                diagnostics.push(Diagnostic::error(
                                    "E0708",
                                    format!(
                                        "argument of `{callee}` expects `{}`, found `{}`",
                                        param_ty.name(),
                                        arg_ty.name()
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                    if targets.len() != rets.len() {
                        diagnostics.push(Diagnostic::error(
                            "E0708",
                            format!(
                                "`{callee}` returns {} value(s), call has {} target(s)",
                                rets.len(),
                                targets.len()
                            ),
                            *span,
                        ));
                    }
                    for (target, ret) in targets.iter().zip(rets) {
                        check_value(ctx, *target, *ret, span, diagnostics);
                    }
                }
                Some(_) => {
                    // `print` accepts one argument of any type and yields Unit.
                    if args.len() != 1 {
                        diagnostics.push(Diagnostic::error(
                            "E0708",
                            format!("`print` expects 1 argument, found {}", args.len()),
                            *span,
                        ));
                    }
                    for target in targets {
                        check_value(ctx, *target, ValueType::Unit, span, diagnostics);
                    }
                }
            }
        }
    }
}

/// Validate an element-generic array builtin: the result type comes from
/// the array argument's element code (`__arr_new` derives it from the
/// first element). Bounds are a runtime check (E0232).
fn validate_array_builtin(
    ctx: &FnContext,
    callee: &str,
    targets: &[ValueId],
    args: &[ValueId],
    span: &Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let array_ty = match callee {
        "__arr_new" => args
            .first()
            .and_then(|arg| ctx.value_type(*arg))
            .map(|element| match element {
                ValueType::Int => ValueType::Array(0),
                ValueType::Float => ValueType::Array(1),
                ValueType::Bool => ValueType::Array(2),
                ValueType::Str => ValueType::Array(3),
                ValueType::Char => ValueType::Array(4),
                _ => ValueType::Array(0),
            })
            .unwrap_or(ValueType::Array(0)),
        _ => args
            .first()
            .and_then(|arg| ctx.value_type(*arg))
            .unwrap_or(ValueType::Array(0)),
    };
    let result = match callee {
        "__arr_get" => match array_ty {
            ValueType::Array(code) => kyro_interpreter::ARRAY_ELEMS[code],
            _ => ValueType::Unit,
        },
        // contains/index_of are element-generic but scalar-typed results.
        "contains" => ValueType::Bool,
        "index_of" => ValueType::Int,
        // sum: Int for Array<Int>, Float for Array<Float>.
        "sum" => match array_ty {
            ValueType::Array(1) => ValueType::Float,
            _ => ValueType::Int,
        },
        // min/max return the element type.
        "min" | "max" => match array_ty {
            ValueType::Array(code) => kyro_interpreter::ARRAY_ELEMS[code],
            _ => ValueType::Int,
        },
        // slice and sort return fresh arrays of the same element type, as
        // do insert/remove/concat.
        "slice" | "sort" | "insert" | "remove" | "concat" => array_ty,
        // first/last return the element type.
        "first" | "last" => match array_ty {
            ValueType::Array(code) => kyro_interpreter::ARRAY_ELEMS[code],
            _ => ValueType::Int,
        },
        _ => array_ty,
    };
    let expected_args = match callee {
        "__arr_new" => args.len(), // any count
        "push" => 2,
        "set" => 3,
        "insert" => 3,
        "remove" => 2,
        "concat" => 2,
        "slice" => 3,
        "len" | "reverse" | "sum" | "min" | "max" | "sort" | "first" | "last" => 1,
        _ => 2,
    };
    if callee != "__arr_new" && args.len() != expected_args {
        diagnostics.push(Diagnostic::error(
            "E0708",
            format!("`{callee}` expects {expected_args} argument(s), found {}", args.len()),
            *span,
        ));
    }
    // The array argument must be an array.
    if callee != "__arr_new" {
        if let Some(arg_ty) = args.first().and_then(|arg| ctx.value_type(*arg)) {
            if !matches!(arg_ty, ValueType::Array(_)) {
                diagnostics.push(Diagnostic::error(
                    "E0706",
                    format!(
                        "first argument of `{callee}` must be an array, found `{}`",
                        arg_ty.name()
                    ),
                    *span,
                ));
            }
        }
    }
    for target in targets {
        check_value(ctx, *target, result, span, diagnostics);
    }
}

fn validate_terminator(
    ctx: &FnContext,
    block: BlockId,
    terminator: &Terminator,
    block_count: usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let check_target = |target: BlockId, span: Span, diagnostics: &mut Vec<Diagnostic>| {
        if target.0 >= block_count {
            diagnostics.push(Diagnostic::error(
                "E0709",
                format!(
                    "block {} of `{}` jumps to missing block {}",
                    block.0, ctx.function.name, target.0
                ),
                span,
            ));
        }
    };
    match terminator {
        Terminator::Return { values, span } => {
            let rets = &ctx.function.rets;
            if values.len() != rets.len() {
                diagnostics.push(Diagnostic::error(
                    "E0710",
                    format!(
                        "`{}` returns {} value(s) but declares {}",
                        ctx.function.name,
                        values.len(),
                        rets.len()
                    ),
                    *span,
                ));
            }
            for (value, ret) in values.iter().zip(rets) {
                let value_ty = ctx.value_type(*value).unwrap_or(ValueType::Unit);
                if value_ty != *ret {
                    diagnostics.push(Diagnostic::error(
                        "E0710",
                        format!(
                            "`{}` returns `{}` but declares `{}`",
                            ctx.function.name,
                            value_ty.name(),
                            ret.name()
                        ),
                        *span,
                    ));
                }
            }
        }
        Terminator::Jump { target } => check_target(*target, ctx.function.name_span, diagnostics),
        Terminator::Branch {
            condition,
            then_block,
            else_block,
            span,
        } => {
            let condition_ty = ctx.value_type(*condition).unwrap_or(ValueType::Unit);
            if condition_ty != ValueType::Bool {
                diagnostics.push(Diagnostic::error(
                    "E0711",
                    format!("branch condition must be `Bool`, found `{}`", condition_ty.name()),
                    *span,
                ));
            }
            check_target(*then_block, *span, diagnostics);
            check_target(*else_block, *span, diagnostics);
        }
    }
}

fn check_value(
    ctx: &FnContext,
    value: ValueId,
    expected: ValueType,
    span: &Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match ctx.value_type(value) {
        None => diagnostics.push(Diagnostic::error(
            "E0702",
            format!("reference to missing value {} in `{}`", value.0, ctx.function.name),
            *span,
        )),
        Some(actual) if actual != expected => diagnostics.push(Diagnostic::error(
            "E0705",
            format!(
                "value {} has type `{}`, expected `{}`",
                value.0,
                actual.name(),
                expected.name()
            ),
            *span,
        )),
        Some(_) => {}
    }
}
