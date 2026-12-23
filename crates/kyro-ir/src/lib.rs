//! Kyro IR: a small, typed, validated intermediate representation.
//!
//! The IR is built only from programs that passed `kyro-semantics`. It uses
//! SSA temporaries plus named, typed slots for variables; control flow is
//! expressed with explicit block terminators. A validator proves structural
//! and typing invariants, and a temporary evaluator executes the IR so the
//! lowering can be tested against the AST interpreter until LLVM exists.
//!
//! `shortcut: the IR evaluator is a test oracle; native code generation
//! replaces it when the LLVM backend lands.`

#![forbid(unsafe_code)]

use std::collections::HashMap;

use kyro_ast::{
    BinaryOp, Block as AstBlock, ElseBranch, Expr, ExprKind, FnDecl, MatchArm, Pattern, Program,
    Stmt, TypeExpr, UnaryOp,
};
use kyro_diagnostics::{Diagnostic, Span};
use kyro_interpreter::Value;

pub mod eval;
pub mod validate;

pub use kyro_interpreter::{ARRAY_ELEMS, ValueType};
pub use validate::validate;
pub use eval::run;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ValueId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

#[derive(Clone, Debug)]
pub enum Constant {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Char(char),
}

impl Constant {
    /// The zero value of a type, used when a struct literal omits a field
    /// (the checker already rejects this; this keeps lowering total).
    pub fn zero(ty: ValueType) -> Constant {
        match ty {
            ValueType::Int => Constant::Int(0),
            ValueType::Float => Constant::Float(0.0),
            ValueType::Bool => Constant::Bool(false),
            ValueType::Str => Constant::Str(String::new()),
            ValueType::Char => Constant::Char('\0'),
            ValueType::Unit => Constant::Unit,
            // Arrays have no literal zero: an empty array handle. Lowering
            // never emits this (the checker rejects uninitialized arrays);
            // it exists to keep `zero` total.
            ValueType::Array(_) => Constant::Int(0),
        }
    }

    pub fn value_type(&self) -> ValueType {
        match self {
            Constant::Unit => ValueType::Unit,
            Constant::Int(_) => ValueType::Int,
            Constant::Float(_) => ValueType::Float,
            Constant::Bool(_) => ValueType::Bool,
            Constant::Str(_) => ValueType::Str,
            Constant::Char(_) => ValueType::Char,
        }
    }
}

impl From<&Constant> for Value {
    fn from(constant: &Constant) -> Value {
        match constant {
            Constant::Unit => Value::Unit,
            Constant::Int(v) => Value::Int(*v),
            Constant::Float(v) => Value::Float(*v),
            Constant::Bool(v) => Value::Bool(*v),
            Constant::Str(v) => Value::Str(v.clone()),
            Constant::Char(v) => Value::Char(*v),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub name: String,
    pub ty: ValueType,
    pub mutable: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: ValueType,
    pub slot: SlotId,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Instruction {
    Const {
        target: ValueId,
        value: Constant,
        span: Span,
    },
    Load {
        target: ValueId,
        source: SlotId,
        span: Span,
    },
    Store {
        target: SlotId,
        value: ValueId,
        span: Span,
    },
    Binary {
        target: ValueId,
        op: BinaryOp,
        lhs: ValueId,
        rhs: ValueId,
        span: Span,
    },
    Unary {
        target: ValueId,
        op: UnaryOp,
        operand: ValueId,
        span: Span,
    },
    Call {
        targets: Vec<ValueId>,
        callee: String,
        args: Vec<ValueId>,
        span: Span,
    },
    /// Release heap memory owned by `value` (String today). A no-op in
    /// the interpreter and IR evaluator (values are owned/Rc there);
    /// native codegen emits a `free`. Emitted at scope exit in reverse
    /// declaration order by the lowerer (ADR-0005 drop order).
    Drop {
        value: ValueId,
        ty: ValueType,
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub enum Terminator {
    Return {
        values: Vec<ValueId>,
        span: Span,
    },
    Jump {
        target: BlockId,
    },
    Branch {
        condition: ValueId,
        then_block: BlockId,
        else_block: BlockId,
        span: Span,
    },
}

#[derive(Clone, Debug, Default)]
pub struct IrBlock {
    pub instructions: Vec<Instruction>,
    pub terminator: Option<Terminator>,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub name_span: Span,
    /// Return types: one per field. A struct-returning function returns one
    /// value per field (flattened); base-type functions return a single
    /// value; `Unit` functions return one `Unit` value.
    pub rets: Vec<ValueType>,
    /// Value types indexed by `ValueId`.
    pub value_types: Vec<ValueType>,
    pub slots: Vec<Slot>,
    pub params: Vec<Param>,
    pub blocks: Vec<IrBlock>,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub functions: Vec<Function>,
    /// Host functions (C ABI, no body): registered so calls resolve and
    /// codegen emits `declare` + links the host library.
    pub externs: Vec<ExternSig>,
}

/// The signature of an extern (host-provided) function.
#[derive(Clone, Debug)]
pub struct ExternSig {
    pub name: String,
    pub params: Vec<ValueType>,
    pub rets: Vec<ValueType>,
}

impl Module {
    pub fn externs(&self) -> &[ExternSig] {
        &self.externs
    }
}

/// Incrementally build one IR function.
pub struct FunctionBuilder {
    function: Function,
    current: usize,
}

impl FunctionBuilder {
    pub fn new(name: &str, name_span: Span, rets: Vec<ValueType>) -> Self {
        FunctionBuilder {
            function: Function {
                name: name.to_string(),
                name_span,
                rets,
                value_types: Vec::new(),
                slots: Vec::new(),
                params: Vec::new(),
                blocks: vec![IrBlock::default()],
            },
            current: 0,
        }
    }

    pub fn add_slot(&mut self, name: &str, ty: ValueType, mutable: bool, span: Span) -> SlotId {
        let slot = SlotId(self.function.slots.len());
        self.function.slots.push(Slot {
            name: name.to_string(),
            ty,
            mutable,
            span,
        });
        slot
    }

    pub fn add_param(&mut self, name: &str, ty: ValueType, slot: SlotId, span: Span) {
        self.function.params.push(Param {
            name: name.to_string(),
            ty,
            slot,
            span,
        });
    }

    pub fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.function.blocks.len());
        self.function.blocks.push(IrBlock::default());
        id
    }

    pub fn switch_to(&mut self, block: BlockId) {
        self.current = block.0;
    }

    pub fn current_block(&self) -> BlockId {
        BlockId(self.current)
    }

    pub fn is_terminated(&self) -> bool {
        self.function.blocks[self.current].terminator.is_some()
    }

    pub fn value_type(&self, value: ValueId) -> ValueType {
        self.function.value_types.get(value.0).copied().unwrap_or(ValueType::Unit)
    }

    fn define(&mut self, ty: ValueType) -> ValueId {
        let id = ValueId(self.function.value_types.len());
        self.function.value_types.push(ty);
        id
    }

    pub fn emit(&mut self, instruction: Instruction) {
        self.function.blocks[self.current].instructions.push(instruction);
    }

    pub fn constant(&mut self, constant: Constant, span: Span) -> ValueId {
        let ty = constant.value_type();
        let target = self.define(ty);
        self.emit(Instruction::Const { target, value: constant, span });
        target
    }

    pub fn load(&mut self, source: SlotId, span: Span) -> ValueId {
        let ty = self
            .function
            .slots
            .get(source.0)
            .map(|slot| slot.ty)
            .unwrap_or(ValueType::Unit);
        let target = self.define(ty);
        self.emit(Instruction::Load { target, source, span });
        target
    }

    pub fn store(&mut self, target: SlotId, value: ValueId, span: Span) {
        self.emit(Instruction::Store { target, value, span });
    }

    /// Emit a Drop for `value`. The type is read from the value register.
    pub fn drop(&mut self, value: ValueId, span: Span) {
        let ty = self.value_type(value);
        self.emit(Instruction::Drop { value, ty, span });
    }

    pub fn binary(&mut self, op: BinaryOp, lhs: ValueId, rhs: ValueId, span: Span) -> ValueId {
        let lhs_ty = self.value_type(lhs);
        let rhs_ty = self.value_type(rhs);
        let ty = match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::And
            | BinaryOp::Or => ValueType::Bool,
            // Concatenation yields String even when both operands are
            // Chars (Char + Char -> String, like the interpreter).
            BinaryOp::Add
                if matches!(lhs_ty, ValueType::Str | ValueType::Char)
                    && matches!(rhs_ty, ValueType::Str | ValueType::Char) =>
            {
                ValueType::Str
            }
            _ => lhs_ty,
        };
        let target = self.define(ty);
        self.emit(Instruction::Binary { target, op, lhs, rhs, span });
        target
    }

    pub fn unary(&mut self, op: UnaryOp, operand: ValueId, span: Span) -> ValueId {
        let ty = self.value_type(operand);
        let target = self.define(ty);
        self.emit(Instruction::Unary { target, op, operand, span });
        target
    }

    pub fn call(
        &mut self,
        callee: &str,
        args: Vec<ValueId>,
        targets: Vec<ValueType>,
        span: Span,
    ) -> Vec<ValueId> {
        let targets = targets
            .into_iter()
            .map(|ty| self.define(ty))
            .collect::<Vec<_>>();
        self.emit(Instruction::Call {
            targets: targets.clone(),
            callee: callee.to_string(),
            args,
            span,
        });
        targets
    }

    pub fn ret(&mut self, values: Vec<ValueId>, span: Span) {
        self.function.blocks[self.current].terminator = Some(Terminator::Return { values, span });
    }

    pub fn jump(&mut self, target: BlockId) {
        self.function.blocks[self.current].terminator = Some(Terminator::Jump { target });
    }

    pub fn branch(
        &mut self,
        condition: ValueId,
        then_block: BlockId,
        else_block: BlockId,
        span: Span,
    ) {
        self.function.blocks[self.current].terminator = Some(Terminator::Branch {
            condition,
            then_block,
            else_block,
            span,
        });
    }

    pub fn finish(self) -> Function {
        self.function
    }
}

/// Lower a **checked** program into IR. The program must have passed
/// `kyro_semantics::check`; lowering assumes names, types, and arity are
/// valid and reports `E07xx` diagnostics if its own assumptions are violated.
pub fn lower(program: &Program) -> Result<Module, Vec<Diagnostic>> {
    let mut signatures: HashMap<String, Vec<ValueType>> = HashMap::new();
    signatures.insert("print".to_string(), vec![ValueType::Unit]);
    // Lowering-internal: binds a static literal into owned memory (native
    // free at drop time); a no-op in the interpreter/evaluator.
    signatures.insert("str_copy".to_string(), vec![ValueType::Str]);
    // Lowering-internal: unique array-table handle (shallow copy; element
    // buffers are shared bump-arena data). No-op in the evaluator.
    signatures.insert("arr_copy".to_string(), vec![ValueType::Array(0)]);
    signatures.insert("abs".to_string(), vec![ValueType::Int]);
    signatures.insert("min".to_string(), vec![ValueType::Int]);
    signatures.insert("max".to_string(), vec![ValueType::Int]);
    signatures.insert("sqrt".to_string(), vec![ValueType::Float]);
    signatures.insert("floor".to_string(), vec![ValueType::Float]);
    signatures.insert("ceil".to_string(), vec![ValueType::Float]);
    signatures.insert("pow".to_string(), vec![ValueType::Float]);
    signatures.insert("round".to_string(), vec![ValueType::Float]);
    signatures.insert("len".to_string(), vec![ValueType::Int]);
    signatures.insert("chr".to_string(), vec![ValueType::Char]);
    signatures.insert("char_at".to_string(), vec![ValueType::Char]);
    signatures.insert("code_at".to_string(), vec![ValueType::Int]);
    signatures.insert("to_int".to_string(), vec![ValueType::Int]);
    signatures.insert("to_float".to_string(), vec![ValueType::Float]);
    signatures.insert("upper".to_string(), vec![ValueType::Str]);
    signatures.insert("lower".to_string(), vec![ValueType::Str]);
    signatures.insert("trim".to_string(), vec![ValueType::Str]);
    signatures.insert("trim_start".to_string(), vec![ValueType::Str]);
    signatures.insert("trim_end".to_string(), vec![ValueType::Str]);
    signatures.insert("contains".to_string(), vec![ValueType::Bool]);
    signatures.insert("starts_with".to_string(), vec![ValueType::Bool]);
    signatures.insert("ends_with".to_string(), vec![ValueType::Bool]);
    // split/join: Array(Str) is element code 3 (kyro_semantics::ARRAY_ELEMS).
    signatures.insert("split".to_string(), vec![ValueType::Array(3)]);
    signatures.insert("join".to_string(), vec![ValueType::Str]);
    signatures.insert("repeat".to_string(), vec![ValueType::Str]);
    signatures.insert("pad_left".to_string(), vec![ValueType::Str]);
    signatures.insert("pad_right".to_string(), vec![ValueType::Str]);
    signatures.insert("find".to_string(), vec![ValueType::Int]);
    signatures.insert("replace".to_string(), vec![ValueType::Str]);
    signatures.insert("substring".to_string(), vec![ValueType::Str]);
    // File I/O (M37): mirror the checker's rows (keep in sync with
    // kyro_semantics::BUILTINS).
    signatures.insert("read_file".to_string(), vec![ValueType::Str]);
    signatures.insert("write_file".to_string(), vec![ValueType::Bool]);
    signatures.insert("append_file".to_string(), vec![ValueType::Bool]);
    signatures.insert("file_exists".to_string(), vec![ValueType::Bool]);
    signatures.insert("read_dir".to_string(), vec![ValueType::Array(3)]);
    signatures.insert("env_get".to_string(), vec![ValueType::Str]);
    signatures.insert("remove_file".to_string(), vec![ValueType::Bool]);
    // Time (M40): mirror the checker's rows.
    signatures.insert("now_unix".to_string(), vec![ValueType::Int]);
    signatures.insert("now_ms".to_string(), vec![ValueType::Int]);
    signatures.insert("sleep_ms".to_string(), vec![ValueType::Unit]);
    // Array builtins are element-generic: their result types are derived at
    // lowering/validation time from the array argument's element code, so
    // no static signature is registered (the validator special-cases them).
    // Extern (host) functions: their signature registers like any other
    // callee, and the module records it for codegen.
    let mut externs = Vec::new();
    for extern_decl in &program.externs {
        let params: Vec<ValueType> = extern_decl
            .params
            .iter()
            .map(|p| ValueType::from_name(&p.ty.name).unwrap_or(ValueType::Unit))
            .collect();
        let rets = vec![extern_decl
            .return_type
            .as_ref()
            .map(|t| ValueType::from_name(&t.name).unwrap_or(ValueType::Unit))
            .unwrap_or(ValueType::Unit)];
        signatures.insert(extern_decl.name.clone(), rets.clone());
        externs.push(ExternSig {
            name: extern_decl.name.clone(),
            params,
            rets,
        });
    }
    let mut structs = struct_table(program);
    // Enum values flatten like structs: the tag plus one slot per variant
    // payload, concatenated in variant order (only the active variant's
    // payload slots are ever read). Plain enums — no payloads anywhere —
    // keep the single-Int-tag representation from Milestone 10a.
    let mut variants: HashMap<String, VariantInfo> = HashMap::new();
    for enum_decl in &program.enums {
        let has_payloads = enum_decl
            .variants
            .iter()
            .any(|v| !v.payload_types.is_empty());
        if has_payloads {
            let mut layout = vec![("$tag".to_string(), ValueType::Int)];
            for (tag, variant) in enum_decl.variants.iter().enumerate() {
                let payload_types: Vec<ValueType> = variant
                    .payload_types
                    .iter()
                    .map(|t| ValueType::from_name(&t.name).unwrap_or(ValueType::Unit))
                    .collect();
                variants.insert(
                    variant.name.clone(),
                    VariantInfo {
                        enum_name: enum_decl.name.clone(),
                        tag,
                        payload_types: payload_types.clone(),
                        payload_base: layout.len(),
                    },
                );
                for (i, ty) in payload_types.iter().enumerate() {
                    layout.push((format!("$v{tag}.{i}"), *ty));
                }
            }
            structs.insert(enum_decl.name.clone(), layout);
        } else {
            for (tag, variant) in enum_decl.variants.iter().enumerate() {
                variants.insert(
                    variant.name.clone(),
                    VariantInfo {
                        enum_name: enum_decl.name.clone(),
                        tag,
                        payload_types: Vec::new(),
                        payload_base: 1,
                    },
                );
            }
        }
    }
    for function in &program.functions {
        let rets = match function.return_type.as_ref().and_then(|t| structs.get(&t.name)) {
            // Struct or payload-enum return: one value per flattened field,
            // in field order.
            Some(fields) => fields.iter().map(|(_, ty)| *ty).collect(),
            None => vec![function
                .return_type
                .as_ref()
                .map(|t| {
                    if program.enums.iter().any(|e| e.name == t.name) {
                        // Plain-enum return: the tag, as an Int.
                        ValueType::Int
                    } else {
                        ValueType::from_name(&t.name).unwrap_or(ValueType::Unit)
                    }
                })
                .unwrap_or(ValueType::Unit)],
        };
        signatures.insert(function.name.clone(), rets);
    }
    // Methods (M11) lower as the free functions they desugar to:
    // `Type__method` with the receiver as the first parameter. The receiver
    // parameter is typed with the impl type name, so the existing param
    // expansion covers it (structs and payload enums expand field-wise; a
    // plain enum receiver is one Int — its tag).
    for impl_block in &program.impls {
        for method in &impl_block.methods {
            let desugared = format!("{}__{}", impl_block.type_name, method.name);
            let rets = match method
                .return_type
                .as_ref()
                .and_then(|t| structs.get(&t.name))
            {
                Some(fields) => fields.iter().map(|(_, ty)| *ty).collect(),
                None => vec![method
                    .return_type
                    .as_ref()
                    .map(|t| {
                        if program.enums.iter().any(|e| e.name == t.name) {
                            ValueType::Int
                        } else {
                            ValueType::from_name(&t.name).unwrap_or(ValueType::Unit)
                        }
                    })
                    .unwrap_or(ValueType::Unit)],
            };
            signatures.insert(desugared.clone(), rets);
        }
    }

    let mut module = Module::default();
    // Struct field tables drive the flattened lowering: a struct value lives
    // as one slot per field (`p.x`, `p.y`, ...), so calls and copies must
    // expand per field.
    let mut fn_params: HashMap<String, Vec<ParamKind>> = HashMap::new();
    let mut ret_structs: HashMap<String, String> = HashMap::new();
    for function in &program.functions {
        let kinds = function
            .params
            .iter()
            .map(|p| {
                // Payload enums register a flattened layout in `structs`
                // (tag + payload slots), so they expand like structs.
                let borrowed = p.ty.name.starts_with('&');
                if structs.contains_key(p.ty.name.trim_start_matches('&')) {
                    ParamKind::Struct
                } else {
                    ParamKind::Base(
                        ValueType::from_name(p.ty.name.trim_start_matches('&')).unwrap_or(ValueType::Unit),
                        borrowed,
                    )
                }
            })
            .collect();
        fn_params.insert(function.name.clone(), kinds);
        if let Some(ty) = function.return_type.as_ref() {
            if structs.contains_key(&ty.name) {
                ret_structs.insert(function.name.clone(), ty.name.clone());
            }
        }
    }
    for impl_block in &program.impls {
        for method in &impl_block.methods {
            let desugared = format!("{}__{}", impl_block.type_name, method.name);
            let kinds = method
                .params
                .iter()
                .map(|p| {
                    if structs.contains_key(p.ty.name.trim_start_matches('&')) {
                        ParamKind::Struct
                    } else {
                        ParamKind::Base(
                            ValueType::from_name(p.ty.name.trim_start_matches('&')).unwrap_or(ValueType::Unit),
                            p.ty.name.starts_with('&'),
                        )
                    }
                })
                .collect();
            fn_params.insert(desugared, kinds);
            if let Some(ty) = method.return_type.as_ref() {
                if structs.contains_key(&ty.name) {
                    ret_structs.insert(
                        format!("{}__{}", impl_block.type_name, method.name),
                        ty.name.clone(),
                    );
                }
            }
        }
    }
    for function in &program.functions {
        module.functions.push(lower_function(
            function,
            &signatures,
            &structs,
            &variants,
            &fn_params,
            &ret_structs,
        ));
    }
    for impl_block in &program.impls {
        for method in &impl_block.methods {
            // Lower methods under their desugared names: the bodies are
            // identical, only the function name changes.
            let mut desugared = method.clone();
            desugared.name = format!("{}__{}", impl_block.type_name, method.name);
            module.functions.push(lower_function(
                &desugared,
                &signatures,
                &structs,
                &variants,
                &fn_params,
                &ret_structs,
            ));
        }
    }
    module.externs = externs;
    Ok(module)
}

/// Field list per struct, shared by lowering paths: a struct value is one
/// (field, type) pair per declared field.
fn struct_table(program: &Program) -> HashMap<String, Vec<(String, ValueType)>> {
    let mut structs = HashMap::new();
    for decl in &program.structs {
        let fields = decl
            .fields
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    ValueType::from_name(&f.ty.name).unwrap_or(ValueType::Unit),
                )
            })
            .collect();
        structs.insert(decl.name.clone(), fields);
    }
    structs
}

/// How a callee expects one parameter: a base value, or a struct that the
/// call site must expand into one argument per field. Base carries the
/// parameter's type so String arguments are copied at the call site (the
/// callee owns and drops its String parameters — a shared pointer would
/// be freed twice). A borrowed parameter (`&T`, M36a) flips that: the
/// caller passes its binding as-is and the callee never drops it.
#[derive(Clone, Copy)]
enum ParamKind {
    Base(ValueType, bool),
    Struct,
}

/// Everything lowering needs to know about one variant: its enum, its tag,
/// and where its payloads sit inside the enum's flattened layout.
#[derive(Clone)]
struct VariantInfo {
    enum_name: String,
    tag: usize,
    payload_types: Vec<ValueType>,
    /// Offset of this variant's first payload slot inside the flattened
    /// enum layout (1 for the first variant: slot 0 is the tag).
    #[allow(dead_code)]
    payload_base: usize,
}

/// If the expression is a struct literal, return its (field, span, value)
/// triples; otherwise `None`.
fn struct_literal_fields(expr: &Expr) -> Option<&[(String, Span, Expr)]> {
    match expr.kind.as_ref() {
        ExprKind::StructLiteral { fields, .. } => Some(fields),
        _ => None,
    }
}

fn lower_function(
    function: &FnDecl,
    signatures: &HashMap<String, Vec<ValueType>>,
    structs: &HashMap<String, Vec<(String, ValueType)>>,
    variants: &HashMap<String, VariantInfo>,
    fn_params: &HashMap<String, Vec<ParamKind>>,
    ret_structs: &HashMap<String, String>,
) -> Function {
    let rets = signatures
        .get(&function.name)
        .cloned()
        .unwrap_or_else(|| vec![ValueType::Unit]);
    let mut lowerer = Lowerer {
        builder: FunctionBuilder::new(&function.name, function.name_span, rets),
        signatures,
        structs,
        variants,
        fn_params,
        struct_scopes: vec![HashMap::new()],
        scopes: vec![HashMap::new()],
        drop_scopes: vec![Vec::new()],
        diagnostics: Vec::new(),
        unreachable_tail: false,
        loop_stack: Vec::new(),
        last_call_targets: Vec::new(),
        ret_structs,
        // This function's own struct return type, if any, for `return <expr>`.
        return_struct: function
            .return_type
            .as_ref()
            .and_then(|t| structs.get(&t.name).cloned()),
    };

    for param in &function.params {
        if let Some(fields) = structs.get(&param.ty.name) {
            // Flattened struct param: one slot per field (`p.x`, `p.y`),
            // each an incoming argument in field order.
            for (field, field_ty) in fields {
                let qualified = format!("{}.{}", param.name, field);
                let slot = lowerer
                    .builder
                    .add_slot(&qualified, *field_ty, false, param.name_span);
                lowerer
                    .builder
                    .add_param(&qualified, *field_ty, slot, param.name_span);
                lowerer.declare(&qualified, slot);
                // Deep ownership (M35b/M35c): the caller hands over unique
                // copies of heap-owning fields (expand_struct_arg), so the
                // callee owns and drops them at function exit.
                if Lowerer::ty_is_heap(field_ty) {
                    if let Some(scope) = lowerer.drop_scopes.last_mut() {
                        scope.push((qualified, slot));
                    }
                }
            }
            lowerer
                .struct_scopes
                .last_mut()
                .unwrap()
                .insert(param.name.clone(), param.ty.name.clone());
        } else {
            // A type that is neither a built-in ValueType nor a struct is an
            // enum; its value is the variant tag, carried as an Int.
            // &T annotations borrow (M36a): the caller keeps ownership, so
            // the parameter is NOT dropped at function exit.
            let param_borrowed = param.ty.name.starts_with('&');
            let inner = param.ty.name.trim_start_matches('&');
            let ty = match ValueType::from_name(inner) {
                Some(ty) => ty,
                None => ValueType::Int,
            };
            let slot = lowerer
                .builder
                .add_slot(&param.name, ty, false, param.name_span);
            lowerer.builder.add_param(&param.name, ty, slot, param.span);
            lowerer.declare(&param.name, slot);
            // User functions own their heap parameters (M33 move rule):
            // the parameter is dropped at function exit — unless borrowed.
            if Lowerer::ty_is_heap(&ty) && !param_borrowed {
                if let Some(scope) = lowerer.drop_scopes.last_mut() {
                    scope.push((param.name.clone(), slot));
                }
            }
        }
    }

    lowerer.lower_block(&function.body);

    if !lowerer.builder.is_terminated() && !lowerer.unreachable_tail {
        // Checked non-Unit functions always return; this terminator is only
        // reached for `Unit` functions that fall off the end.
        let unit = lowerer.builder.constant(Constant::Unit, function.name_span);
        lowerer.emit_all_drops(function.name_span, &[]);
        lowerer.builder.ret(vec![unit], function.name_span);
    }

    lowerer.builder.finish()
}

struct Lowerer<'a> {
    builder: FunctionBuilder,
    signatures: &'a HashMap<String, Vec<ValueType>>,
    structs: &'a HashMap<String, Vec<(String, ValueType)>>,
    /// Variant name -> tag (index in declaration order), global namespace.
    /// Payload variants carry their flattened offsets too.
    variants: &'a HashMap<String, VariantInfo>,
    fn_params: &'a HashMap<String, Vec<ParamKind>>,
    /// Bindings that hold flattened structs, per scope: name -> struct name.
    struct_scopes: Vec<HashMap<String, String>>,
    scopes: Vec<HashMap<String, SlotId>>,
    diagnostics: Vec<Diagnostic>,
    /// Set when control flow made everything after this point unreachable
    /// (e.g. an `if` where both arms return). Lowering continues to emit
    /// into the current (terminated) block only where unavoidable; blocks
    /// and statements past this point are dropped.
    unreachable_tail: bool,
    /// Innermost loop targets: `(condition_block, end_block)` for `break`
    /// and `continue`. Mirrors the checker's loop_depth.
    loop_stack: Vec<(BlockId, BlockId)>,
    /// Per-field targets of the most recently lowered call, when that call
    /// returns a flattened struct (one value per field).
    last_call_targets: Vec<ValueId>,
    /// Callee name -> struct name for functions that return a struct.
    ret_structs: &'a HashMap<String, String>,
    /// Field list of the enclosing function's struct return type, if any.
    return_struct: Option<Vec<(String, ValueType)>>,
    /// Heap-owning bindings per scope, in declaration order: (name, slot).
    /// Scope exit drops them in reverse; Return/Break/Continue emit the
    /// pending drops of every open scope (ADR-0005 drop order).
    drop_scopes: Vec<Vec<(String, SlotId)>>,
}

impl<'a> Lowerer<'a> {
    fn lower_block(&mut self, block: &AstBlock) {
        self.scopes.push(HashMap::new());
        self.struct_scopes.push(HashMap::new());
        self.drop_scopes.push(Vec::new());
        for statement in &block.statements {
            if self.builder.is_terminated() || self.unreachable_tail {
                // Dead code after a terminator is dropped.
                break;
            }
            self.lower_statement(statement);
        }
        self.emit_scope_drops();
        self.drop_scopes.pop();
        self.struct_scopes.pop();
        self.scopes.pop();
    }

    /// Emit Drop instructions for every heap-owning binding still alive in
    /// the open scopes, outermost-last (reverse declaration order within a
    /// scope, innermost scope first). Used before Return/Break/Continue.
    /// `exclude` skips slots whose values flow out (a moved-out return
    /// value still owns its buffer on the native path).
    fn emit_all_drops(&mut self, span: Span, exclude: &[SlotId]) {
        let pending: Vec<SlotId> = self
            .drop_scopes
            .iter()
            .flatten()
            .map(|(_, slot)| *slot)
            .filter(|slot| !exclude.contains(slot))
            .collect();
        for slot in pending.into_iter().rev() {
            let value = self.builder.load(slot, span);
            self.builder.drop(value, span);
        }
    }

    /// Emit Drops for the current scope's bindings (reverse declaration
    /// order) at a normal scope exit. Skipped when the current block is
    /// already terminated: a Return/Break/Continue terminator's
    /// `emit_all_drops` has already dropped everything this scope owns,
    /// and a second pass here would free the same buffers twice.
    fn emit_scope_drops(&mut self) {
        if self.builder.is_terminated() || self.unreachable_tail {
            return;
        }
        let pending: Vec<SlotId> = self
            .drop_scopes
            .last()
            .map(|scope| scope.iter().map(|(_, slot)| *slot).collect())
            .unwrap_or_default();
        let span = Span::default();
        for slot in pending.into_iter().rev() {
            let value = self.builder.load(slot, span);
            self.builder.drop(value, span);
        }
    }

    fn lower_statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Let {
                mutable,
                name,
                ty,
                value,
                name_span,
                ..
            } => {
                // Flattened structs: `let p = Point { x: 1, y: 2 }` becomes
                // one slot per field, named `p.x`, `p.y`, ... Struct copies
                // (`let q = p`) expand the same way.
                if let Some(struct_name) = self.struct_type_of_let(ty, value) {
                    let fields = self.structs.get(&struct_name).cloned().unwrap_or_default();
                    // A struct-returning call is lowered once here; its
                    // per-field targets are then on `last_call_targets`.
                    let call_targets = match value.kind.as_ref() {
                        ExprKind::Call { .. } => {
                            self.lower_expr(value);
                            Some(self.last_call_targets.clone())
                        }
                        _ => None,
                    };
                    let mut values: Vec<(String, ValueType, ValueId)> = Vec::new();
                    for (index, (field, field_ty)) in fields.iter().enumerate() {
                        let value_id = match &call_targets {
                            Some(targets) => {
                                targets.get(index).copied().unwrap_or_else(|| {
                                    self.builder.constant(Constant::zero(*field_ty), *name_span)
                                })
                            }
                            None => match value.kind.as_ref() {
                                ExprKind::StructLiteral { fields: literal, .. } => {
                                    match literal.iter().find(|(f, _, _)| f == field) {
                                        Some((_, _, v)) => self.lower_expr(v),
                                        None => {
                                            self.error(
                                                "E0704",
                                                format!(
                                                    "lowering assumption violated: struct literal for \
                                                     `{name}` is missing field `{field}`"
                                                ),
                                                *name_span,
                                            );
                                            self.builder
                                                .constant(Constant::zero(*field_ty), *name_span)
                                        }
                                    }
                                }
                                ExprKind::Ident { name: src, span: src_span } => {
                                    let fields = fields.clone();
                                    match self.flattened_source_fields(src, &fields, *src_span) {
                                        Some(values) => values[index].clone(),
                                        None => {
                                            self.error(
                                                "E0704",
                                                format!("read of unknown slot `{src}.{field}`"),
                                                *src_span,
                                            );
                                            self.builder.constant(Constant::Unit, *name_span)
                                        }
                                    }
                                }
                                _ => {
                                    self.error(
                                        "E0704",
                                        "lowering assumption violated: struct values come from \
                                         literals or other structs"
                                            .to_string(),
                                        *name_span,
                                    );
                                    self.builder.constant(Constant::Unit, *name_span)
                                }
                            },
                        };
                        // A String field must not share the source binding's
                        // buffer: the source drops at ITS scope exit while
                        // this struct outlives it.
                        let value_id = self.owning_copy(value_id, *name_span);
                        values.push((field.clone(), *field_ty, value_id));
                    }
                    self.declare_struct_binding(name, &struct_name, values, *mutable, *name_span);
                    return;
                }

                let value_id = self.lower_expr(value);
                let slot_ty = match ty {
                    Some(annotated) => {
                        ValueType::from_name(&annotated.name).unwrap_or(ValueType::Unit)
                    }
                    None => self.builder.value_type(value_id),
                };
                let slot = self.builder.add_slot(name, slot_ty, *mutable, *name_span);
                self.builder.store(slot, value_id, *name_span);
                self.declare(name, slot);
                // Heap-owning bindings own their storage at scope exit, so
                // the slot must hold a UNIQUE copy: bind through str_copy
                // (strings) or arr_copy (array tables). A literal is static
                // data (never free-able); anything else may be a shared
                // pointer. Fresh allocations (str_copy results, array
                // literals, split, value-returning array builtins) pass
                // through unchanged.
                if Self::ty_is_heap(&slot_ty) {
                    if !Self::is_str_copy_call(value) {
                        let owned = self.owning_copy(value_id, *name_span);
                        self.builder.store(slot, owned, *name_span);
                    }
                    if let Some(scope) = self.drop_scopes.last_mut() {
                        scope.push((name.clone(), slot));
                    }
                }
                // A plain-enum binding (M10a single-tag representation) still
                // needs to resolve as a method receiver (M11): register its
                // type in `struct_scopes` without a flattened layout.
                if let Some(type_name) = self.enum_type_of_let(ty, value) {
                    if let Some(scope) = self.struct_scopes.last_mut() {
                        scope.insert(name.clone(), type_name);
                    }
                }
            }
            Stmt::Assign {
                name,
                name_span,
                value,
                ..
            } => {
                // Whole-struct reassignment: store into each flattened
                // field slot.
                if let Some(fields) = self.struct_fields_of(name) {
                    let fields = fields.to_vec();
                    let call_targets = match value.kind.as_ref() {
                        ExprKind::Call { .. } => {
                            self.lower_expr(value);
                            Some(self.last_call_targets.clone())
                        }
                        _ => None,
                    };
                    for (index, (field, field_ty)) in fields.iter().enumerate() {
                        let value_id = match &call_targets {
                            Some(targets) => targets.get(index).copied().unwrap_or_else(|| {
                                self.builder.constant(Constant::zero(*field_ty), *name_span)
                            }),
                            None => match value.kind.as_ref() {
                                ExprKind::StructLiteral { fields: literal, .. } => {
                                    match literal.iter().find(|(f, _, _)| f == field) {
                                        Some((_, _, v)) => self.lower_expr(v),
                                        None => {
                                            self.error(
                                                "E0704",
                                                format!(
                                                    "lowering assumption violated: struct literal for \
                                                     `{name}` is missing field `{field}`"
                                                ),
                                                *name_span,
                                            );
                                            self.builder
                                                .constant(Constant::zero(*field_ty), *name_span)
                                        }
                                    }
                                }
                                ExprKind::Ident { name: src, span: src_span } => {
                                    let fields = fields.clone();
                                    match self.flattened_source_fields(src, &fields, *src_span) {
                                        Some(values) => values[index].clone(),
                                        None => {
                                            self.error(
                                                "E0704",
                                                format!("read of unknown slot `{src}.{field}`"),
                                                *src_span,
                                            );
                                            self.builder.constant(Constant::Unit, *name_span)
                                        }
                                    }
                                }
                                _ => {
                                    self.error(
                                        "E0704",
                                        "lowering assumption violated: struct values come from \
                                         literals or other structs"
                                            .to_string(),
                                        *name_span,
                                    );
                                    self.builder.constant(Constant::Unit, *name_span)
                                }
                            },
                        };
                        match self.lookup(&format!("{name}.{field}")) {
                            Some(slot) => {
                                // String fields are copied in (the field's
                                // slot owns its buffer uniquely). Copy the
                                // incoming value BEFORE dropping the old
                                // buffer: the source may be this same struct
                                // (`p = p` via a call is impossible, but
                                // `p = q` where q aliases p's field does not
                                // exist in checked code; copy-first is still
                                // the cheap safe order).
                                let value_id = self.owning_copy(value_id, *name_span);
                                if self.function_slot_is_heap(slot) {
                                    let old = self.builder.load(slot, *name_span);
                                    self.builder.drop(old, *name_span);
                                }
                                self.builder.store(slot, value_id, *name_span)
                            }
                            None => self.error(
                                "E0704",
                                format!("assignment to unknown slot `{name}.{field}`"),
                                *name_span,
                            ),
                        }
                    }
                    return;
                }

                let value_id = self.lower_expr(value);
                match self.lookup(name) {
                    Some(slot) => {
                        // Heap-owning slots (strings, array tables) own
                        // their buffer uniquely: the old value is dropped
                        // before the overwrite, and the incoming value is
                        // copied in (fresh allocs from str_copy/array
                        // builtins pass through unchanged).
                        let is_heap_slot = self.function_slot_is_heap(slot);
                        if is_heap_slot {
                            let already_owned = Self::is_str_copy_call(value);
                            let incoming = if already_owned {
                                value_id
                            } else {
                                self.owning_copy(value_id, *name_span)
                            };
                            // Copy BEFORE the drop: the incoming value may
                            // share the old buffer (`s = s`, or a field of
                            // the old value) and must survive it.
                            let old = self.builder.load(slot, *name_span);
                            self.builder.drop(old, *name_span);
                            self.builder.store(slot, incoming, *name_span);
                        } else {
                            self.builder.store(slot, value_id, *name_span);
                        }
                    }
                    None => self.error(
                        "E0704",
                        format!("assignment to unknown slot `{name}`"),
                        *name_span,
                    ),
                }
            }
            Stmt::Expr(expr) => {
                self.lower_expr(expr);
            }
            // The parser produces `match` as an expression (Stmt::Expr); a
            // bare Stmt::Match never reaches the IR.
            Stmt::Match { .. } => {}
            Stmt::StructLiteral { fields, .. } => {
                // A bare struct literal as a statement: evaluate for effects.
                for (_, _, value) in fields {
                    self.lower_expr(value);
                }
            }
            Stmt::Return { value, span } => {
                // Struct returns flatten to one value per field; a struct
                // literal contributes its field values, a struct binding
                // contributes loads of its `{name}.{field}` slots.
                let mut values: Vec<ValueId> = Vec::new();
                let return_struct = self.return_struct.clone();
                match value {
                    Some(expr) => {
                        if let Some(fields) = return_struct {
                            // `return make()`: the call was lowered once; its
                            // per-field targets are on `last_call_targets`.
                            let call_targets = match expr.kind.as_ref() {
                                ExprKind::Call { .. } => {
                                    self.lower_expr(expr);
                                    Some(self.last_call_targets.clone())
                                }
                                _ => None,
                            };
                            for (index, (field, field_ty)) in fields.iter().enumerate() {
                                let value_id = match &call_targets {
                                    Some(targets) => {
                                        targets.get(index).copied().unwrap_or_else(|| {
                                            self.builder
                                                .constant(Constant::zero(*field_ty), *span)
                                        })
                                    }
                                    None => match expr.kind.as_ref() {
                                        ExprKind::StructLiteral { fields: literal, .. } => {
                                            match literal.iter().find(|(f, _, _)| f == field) {
                                                Some((_, _, v)) => self.lower_expr(v),
                                                None => {
                                                    self.error(
                                                        "E0704",
                                                        format!(
                                                            "lowering assumption violated: struct \
                                                             literal is missing field `{field}`"
                                                        ),
                                                        *span,
                                                    );
                                                    self.builder
                                                        .constant(Constant::zero(*field_ty), *span)
                                                }
                                            }
                                        }
                                        ExprKind::Ident {
                                            name: src,
                                            span: src_span,
                                        } => {
                                            let fields = fields.clone();
                                            match self.flattened_source_fields(
                                                src, &fields, *src_span,
                                            ) {
                                                Some(values) => values[index].clone(),
                                                None => {
                                                    self.error(
                                                        "E0704",
                                                        format!(
                                                            "read of unknown slot `{src}.{field}`"
                                                        ),
                                                        *src_span,
                                                    );
                                                    self.builder.constant(Constant::Unit, *span)
                                                }
                                            }
                                        }
                                        _ => {
                                            self.error(
                                                "E0704",
                                                "lowering assumption violated: struct returns \
                                                 come from literals, bindings, or calls"
                                                    .to_string(),
                                                *span,
                                            );
                                            self.builder.constant(Constant::Unit, *span)
                                        }
                                    },
                                };
                                values.push(value_id);
                            }
                        } else {
                            values.push(self.lower_expr(expr));
                        }
                    }
                    None => {
                        values.push(self.builder.constant(Constant::Unit, *span));
                    }
                }
                // A return leaves every open scope: drop what this function
                // still owns. A value returned by name (`return x`) moves
                // out — its slot keeps owning the buffer and is excluded.
                // For struct returns (`return p`), the Str field slots of
                // the moved binding move out too: the loaded field values
                // are raw buffer pointers, and the caller re-copies them on
                // binding. Excluding them means those buffers leak past the
                // return, which is safe (no double free).
                let mut moved_out: Vec<SlotId> = Vec::new();
                if let Some(Expr { kind, .. }) = value {
                    if let ExprKind::Ident { name, .. } = kind.as_ref() {
                        if let Some(slot) = self.lookup(name) {
                            moved_out.push(slot);
                        }
                    }
                    // A struct return moves the binding's heap field storage
                    // out raw (the caller re-copies tables/buffers on
                    // binding), so their slots are excluded from the
                    // return-path drops; the storage leaks past the return,
                    // which is safe.
                    if let Some(fields) = self.return_struct.as_ref() {
                        if let ExprKind::Ident { name, .. } = kind.as_ref() {
                            for (field, field_ty) in fields {
                                if !Self::ty_is_heap(field_ty) {
                                    continue;
                                }
                                if let Some(slot) = self.lookup(&format!("{name}.{field}")) {
                                    moved_out.push(slot);
                                }
                            }
                        }
                    }
                }
                self.emit_all_drops(*span, &moved_out);
                self.builder.ret(values, *span);
            }
            Stmt::If {
                condition,
                then_block,
                else_branch,
                span,
            } => {
                let condition_id = self.lower_expr(condition);
                let then_block_id = self.builder.new_block();
                let else_block_id = self.builder.new_block();
                self.builder
                    .branch(condition_id, then_block_id, else_block_id, *span);

                self.builder.switch_to(then_block_id);
                self.lower_block(then_block);
                let then_continues = !self.builder.is_terminated() && !self.unreachable_tail;
                // The arm's tail is wherever lowering ended (nested `if`/`&&`
                // create blocks past the entry block).
                let then_tail = self.builder.current_block();

                self.builder.switch_to(else_block_id);
                match else_branch {
                    Some(ElseBranch::Block(block)) => self.lower_block(block),
                    Some(ElseBranch::If(nested)) => self.lower_statement(nested),
                    None => {}
                }
                let else_continues = !self.builder.is_terminated() && !self.unreachable_tail;
                let else_tail = self.builder.current_block();

                if then_continues || else_continues {
                    // At least one arm falls through: a merge block is needed
                    // and reachable from that arm.
                    let merge_block_id = self.builder.new_block();
                    if then_continues {
                        self.builder.switch_to(then_tail);
                        self.builder.jump(merge_block_id);
                    }
                    if else_continues {
                        self.builder.switch_to(else_tail);
                        self.builder.jump(merge_block_id);
                    }
                    self.builder.switch_to(merge_block_id);
                } else {
                    // Both arms return: control never merges and everything
                    // after this `if` is unreachable. The current block is
                    // the (terminated) tail of one arm; lower_block drops
                    // any following statements via the flag.
                    self.unreachable_tail = true;
                }
            }
            Stmt::While {
                condition, body, ..
            } => {
                let condition_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let end_block = self.builder.new_block();

                self.builder.jump(condition_block);
                self.builder.switch_to(condition_block);
                let condition_id = self.lower_expr(condition);
                self.builder
                    .branch(condition_id, body_block, end_block, condition.span());

                self.loop_stack.push((condition_block, end_block));
                self.builder.switch_to(body_block);
                self.lower_block(body);
                self.loop_stack.pop();
                if !self.builder.is_terminated() {
                    self.builder.jump(condition_block);
                }

                self.builder.switch_to(end_block);
            }
            Stmt::Break { span } => match self.loop_stack.last() {
                Some(&(_, end_block)) => {
                    // Leaving the loop (and every open scope inside it).
                    self.emit_all_drops(*span, &[]);
                    self.builder.jump(end_block);
                }
                None => self.error(
                    "E0704",
                    "lowering assumption violated: `break` outside a loop reached the IR",
                    *span,
                ),
            },
            Stmt::Continue { span } => match self.loop_stack.last() {
                Some(&(condition_block, _)) => {
                    // Continue leaves the iteration's scopes; loop variables
                    // live in the enclosing scope and are not dropped here.
                    self.emit_all_drops(*span, &[]);
                    self.builder.jump(condition_block);
                }
                None => self.error(
                    "E0704",
                    "lowering assumption violated: `continue` outside a loop reached the IR",
                    *span,
                ),
            },
            Stmt::Loop { body, .. } => {
                let body_block = self.builder.new_block();
                let end_block = self.builder.new_block();

                self.builder.jump(body_block);
                self.loop_stack.push((body_block, end_block));
                self.builder.switch_to(body_block);
                self.lower_block(body);
                self.loop_stack.pop();
                if !self.builder.is_terminated() {
                    // Unbounded loop: fall-through goes back to the top. A
                    // body that always returns needs no back edge.
                    self.builder.jump(body_block);
                }

                self.builder.switch_to(end_block);
            }
            Stmt::For {
                name,
                name_span,
                start,
                end,
                body,
                span,
            } => {
                // Desugar into a counter slot plus a step block so `continue`
                // still advances the counter:
                //   slot i = start; goto cond; cond: if i < end -> body else end;
                //   body: ...; step: i = i + 1; goto cond
                let start_id = self.lower_expr(start);
                let end_id = self.lower_expr(end);
                let counter = self.builder.add_slot(name, ValueType::Int, false, *name_span);
                self.builder.store(counter, start_id, *name_span);

                let condition_block = self.builder.new_block();
                let body_block = self.builder.new_block();
                let step_block = self.builder.new_block();
                let end_block = self.builder.new_block();

                self.builder.jump(condition_block);
                self.builder.switch_to(condition_block);
                let current = self.builder.load(counter, *name_span);
                let keep_going = self.builder.binary(
                    BinaryOp::Lt,
                    current,
                    end_id,
                    start.span().merge(end.span()),
                );
                self.builder
                    .branch(keep_going, body_block, end_block, *span);

                self.loop_stack.push((step_block, end_block));
                self.builder.switch_to(body_block);
                self.scopes.push(HashMap::new());
                self.declare(name, counter);
                self.lower_block(body);
                self.scopes.pop();
                self.loop_stack.pop();
                if !self.builder.is_terminated() {
                    self.builder.jump(step_block);
                }

                self.builder.switch_to(step_block);
                let current = self.builder.load(counter, *name_span);
                let one = self.builder.constant(Constant::Int(1), *span);
                let next = self.builder.binary(BinaryOp::Add, current, one, *span);
                self.builder.store(counter, next, *span);
                self.builder.jump(condition_block);

                self.builder.switch_to(end_block);
            }
        }
    }

    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
    ) -> ValueId {
        // `&&`/`||` must not evaluate the right operand eagerly; lower them to
        // a branch so the IR keeps short-circuit semantics.
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let lhs_id = self.lower_expr(lhs);
            let eval_rhs_block = self.builder.new_block();
            let merge_block = self.builder.new_block();
            let result_slot = self
                .builder
                .add_slot("%and_or", ValueType::Bool, true, span);

            // Seed the result with the short-circuit value: `&&` is false
            // when the left side is false, `||` is true when it is true.
            let short_value = self
                .builder
                .constant(Constant::Bool(matches!(op, BinaryOp::Or)), span);
            self.builder.store(result_slot, short_value, span);

            match op {
                BinaryOp::And => self.builder.branch(lhs_id, eval_rhs_block, merge_block, span),
                BinaryOp::Or => self.builder.branch(lhs_id, merge_block, eval_rhs_block, span),
                _ => unreachable!(),
            }

            // The right operand is only lowered on the path that needs it.
            self.builder.switch_to(eval_rhs_block);
            let rhs_id = self.lower_expr(rhs);
            self.builder.store(result_slot, rhs_id, span);
            self.builder.jump(merge_block);

            self.builder.switch_to(merge_block);
            return self.builder.load(result_slot, span);
        }

        let lhs_id = self.lower_expr(lhs);
        let rhs_id = self.lower_expr(rhs);
        self.builder.binary(op, lhs_id, rhs_id, span)
    }

    /// Lower `match target { ... }` as an expression. Plain-enum values are
    /// Int tags, so the whole construct becomes a branch chain: one compare
    /// per variant arm in source order (`_` needs no compare), each arm body
    /// storing its result into a shared slot that the merge block loads.
    fn lower_match(&mut self, target: &Expr, arms: &[MatchArm]) -> ValueId {
        let span = target.span();
        // Payload bindings read the target's flattened slots, so the target
        // must be a named binding (`match s { ... }`). The checker accepts
        // only enum-typed targets; payloads are reachable by name.
        let target_name = match target.kind.as_ref() {
            ExprKind::Ident { name, .. } => Some(name.clone()),
            _ => None,
        };
        // A payload-enum binding stores its flattened slots as
        // `{name}.$tag` + payloads; the tag is read from there. Plain
        // enum targets (and non-ident targets) lower to a tag value.
        let tag = match (&target_name, target.kind.as_ref()) {
            (Some(name), _) if self.struct_fields_of(name).is_some() => {
                match self.lookup(&format!("{name}.$tag")) {
                    Some(slot) => self.builder.load(slot, span),
                    None => {
                        self.error(
                            "E0704",
                            format!("read of unknown slot `{name}.$tag`"),
                            span,
                        );
                        self.builder.constant(Constant::Int(0), span)
                    }
                }
            }
            _ => self.lower_expr(target),
        };
        let merge_block = self.builder.new_block();
        let mut result_slot: Option<SlotId> = None;
        let mut matched = false;

        for arm in arms {
            if matched {
                continue;
            }
            let arm_block = self.builder.new_block();
            let next_block = self.builder.new_block();
            match &arm.pattern {
                Pattern::Wildcard { .. } => {
                    // Catch-all: no comparison, always enters.
                    self.builder.jump(arm_block);
                    matched = true;
                }
                Pattern::Variant {
                    name, name_span, ..
                } => {
                    let tag_const = self.builder.constant(
                        Constant::Int(
                            self.variants.get(name).map(|v| v.tag).unwrap_or(0) as i64
                        ),
                        *name_span,
                    );
                    let is_variant =
                        self.builder.binary(BinaryOp::Eq, tag, tag_const, *name_span);
                    self.builder
                        .branch(is_variant, arm_block, next_block, *name_span);
                }
            }

            self.builder.switch_to(arm_block);
            // Bind pattern idents to the matched value's payload slots
            // (`Circle(x)` binds `x`). The target's slots follow the enum's
            // flattened layout: slot 0 is the tag, variant `tag`'s payloads
            // sit in slots `$v{tag}.0` .. `$v{tag}.n`.
            if let (Some(target), Pattern::Variant { name: variant, bindings, .. }) =
                (target_name.as_deref(), &arm.pattern)
            {
                if let Some(info) = self.variants.get(variant) {
                    let tag = info.tag;
                    for (index, (binding, binding_span)) in bindings.iter().enumerate() {
                        // `_` ignores the payload.
                        if binding == "_" {
                            continue;
                        }
                        let slot_name = format!("{target}.$v{tag}.{index}");
                        match self.lookup(&slot_name) {
                            Some(slot) => {
                                let value = self.builder.load(slot, *binding_span);
                                let binding_slot = self.builder.add_slot(
                                    binding,
                                    self.builder.value_type(value),
                                    false,
                                    *binding_span,
                                );
                                self.builder
                                    .store(binding_slot, value, *binding_span);
                                self.declare(binding, binding_slot);
                            }
                            None => {
                                self.error(
                                    "E0704",
                                    format!("read of unknown payload slot `{slot_name}`"),
                                    *binding_span,
                                );
                            }
                        }
                    }
                }
            }
            // A guard splits the arm: pattern matched but guard false means
            // matching continues with the later arms. The guard runs in the
            // arm block (bindings in scope); the body lowers into its own
            // block so the guard branch has somewhere to go.
            let body_block = if arm.guard.is_some() {
                let guard = match &arm.guard {
                    Some(guard) => guard,
                    None => unreachable!("checked above"),
                };
                let guard_value = self.lower_expr(guard);
                let body_block = self.builder.new_block();
                self.builder
                    .branch(guard_value, body_block, next_block, guard.span());
                Some(body_block)
            } else {
                None
            };
            if let Some(body_block) = body_block {
                self.builder.switch_to(body_block);
            }
            let value = self.lower_expr(&arm.body);
            if !self.builder.is_terminated() {
                // The result slot is typed by the first stored arm value;
                // the checker guarantees all arms share one type.
                let slot = match result_slot {
                    Some(slot) => slot,
                    None => {
                        let ty = self.builder.value_type(value);
                        let slot = self
                            .builder
                            .add_slot("%match", ty, true, span);
                        result_slot = Some(slot);
                        slot
                    }
                };
                self.builder.store(slot, value, span);
                self.builder.jump(merge_block);
            }
            // A returning arm propagates like an if-arm: no merge jump.
            self.builder.switch_to(next_block);
        }

        self.builder.jump(merge_block);
        self.builder.switch_to(merge_block);
        match result_slot {
            Some(slot) => self.builder.load(slot, span),
            // Every arm returned; the merge is unreachable but still needs a
            // well-formed terminator path.
            None => self.builder.constant(Constant::Unit, span),
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> ValueId {
        match expr.kind.as_ref() {
            ExprKind::Int { value, span } => self.builder.constant(Constant::Int(*value), *span),
            ExprKind::Float { value, span } => self.builder.constant(Constant::Float(*value), *span),
            ExprKind::Bool { value, span } => self.builder.constant(Constant::Bool(*value), *span),
            ExprKind::Str { value, span } => {
                self.builder.constant(Constant::Str(value.clone()), *span)
            }
            ExprKind::Char { value, span } => self.builder.constant(Constant::Char(*value), *span),
            ExprKind::Ident { name, span } => {
                // A zero-payload variant name is an enum constant: its tag.
                if let Some(info) = self.variants.get(name) {
                    if info.payload_types.is_empty() {
                        return self
                            .builder
                            .constant(Constant::Int(info.tag as i64), *span);
                    }
                }
                match self.lookup(name) {
                    Some(slot) => self.builder.load(slot, *span),
                    None => {
                        self.error(
                            "E0704",
                            format!("read of unknown slot `{name}`"),
                            *span,
                        );
                        self.builder.constant(Constant::Unit, *span)
                    }
                }
            }
            ExprKind::Unary { op, operand, span } => {
                let operand_id = self.lower_expr(operand);
                self.builder.unary(*op, operand_id, *span)
            }
            ExprKind::Binary {
                op, lhs, rhs, span, ..
            } => self.lower_binary(*op, lhs, rhs, *span),
            ExprKind::Call {
                callee,
                callee_span,
                args,
                ..
            } => {
                // A payload-variant constructor call (`Circle(2.0)`) builds
                // the flattened enum value at the enum's LAYOUT positions:
                // the tag first, then one value per layout slot — zeros for
                // the inactive variants' payload slots, the arguments in the
                // active variant's positions. The full-length target list is
                // remembered so `let s = Circle(2.0)`, `return Circle(2.0)`,
                // and argument expansion consume it field-wise.
                if let Some(info) = self.variants.get(callee) {
                    if !info.payload_types.is_empty() {
                        let layout = self
                            .structs
                            .get(&info.enum_name)
                            .cloned()
                            .unwrap_or_default();
                        let tag = self
                            .builder
                            .constant(Constant::Int(info.tag as i64), *callee_span);
                        let mut values: Vec<Option<ValueId>> =
                            Vec::with_capacity(layout.len());
                        let mut arg_iter = args.iter();
                        for (index, (_, _)) in layout.iter().enumerate() {
                            if index == 0 {
                                values.push(Some(tag));
                            } else if index > info.payload_base - 1
                                && index <= info.payload_base - 1 + info.payload_types.len()
                            {
                                // The active variant's payload positions take
                                // the arguments in order.
                                match arg_iter.next() {
                                    Some(arg) => values.push(Some(self.lower_expr(arg))),
                                    None => values.push(None),
                                }
                            } else {
                                values.push(None);
                            }
                        }
                        let targets: Vec<ValueId> = values
                            .into_iter()
                            .enumerate()
                            .map(|(index, value)| {
                                value.unwrap_or_else(|| {
                                    let ty = layout
                                        .get(index)
                                        .map(|(_, ty)| *ty)
                                        .unwrap_or(ValueType::Unit);
                                    self.builder
                                        .constant(Constant::zero(ty), *callee_span)
                                })
                            })
                            .collect();
                        self.last_call_targets = targets.clone();
                        return targets[targets.len() - 1];
                    }
                }
                // Array builtins are element-generic: derive the result
                // type from the arguments the same way the validator does.
                // (All arguments lower normally — no struct expansion.)
                // String `contains` also lands here; its result is Bool
                // either way, so the name-based route is safe. A user
                // function with the same name (`fn sum(p: Point)`) takes
                // the normal call path — the checker resolves by first
                // argument type, and only the normal path expands struct
                // arguments.
                if (callee == "__arr_new" || callee == "push" || callee == "set"
                    || callee == "contains" || callee == "index_of" || callee == "reverse"
                    || callee == "sum" || callee == "min" || callee == "max"
                    || callee == "slice" || callee == "sort" || callee == "first"
                    || callee == "last" || callee == "insert" || callee == "remove"
                    || callee == "concat")
                    && !self.fn_params.contains_key(callee)
                {
                    let mut arg_ids: Vec<ValueId> = Vec::new();
                    for arg in args {
                        let value_id = self.lower_expr(arg);
                        // A String element stored into an array is owned by
                        // the table's eventual releaser; the source binding
                        // still drops its own copy at scope exit. Array
                        // arguments (concat inputs, slice/sort receivers)
                        // stay shared: builtins return fresh tables and
                        // never free or mutate their inputs.
                        if self.value_is_str(value_id) {
                            arg_ids.push(self.owning_copy(value_id, *callee_span));
                        } else {
                            arg_ids.push(value_id);
                        }
                    }
                    let array_ty = if callee == "__arr_new" {
                        let element = arg_ids
                            .first()
                            .map(|id| self.builder.value_type(*id))
                            .unwrap_or(ValueType::Int);
                        ValueType::Array(
                            ARRAY_ELEMS
                                .iter()
                                .position(|elem| *elem == element)
                                .unwrap_or(0),
                        )
                    } else {
                        arg_ids
                            .first()
                            .map(|id| self.builder.value_type(*id))
                            .unwrap_or(ValueType::Array(0))
                    };
                    // contains/index_of are element-generic too, but their
                    // result is a scalar (Bool/Int), not the array type.
                    let result_ty = match callee.as_str() {
                        "contains" => ValueType::Bool,
                        "index_of" => ValueType::Int,
                        "reverse" => array_ty,
                        // sum: Int for Array<Int>, Float for Array<Float>.
                        "sum" => match array_ty {
                            ValueType::Array(1) => ValueType::Float,
                            _ => ValueType::Int,
                        },
                        // min/max return the element type.
                        "min" | "max" => match array_ty {
                            ValueType::Array(code) => ARRAY_ELEMS[code],
                            _ => ValueType::Int,
                        },
                        // slice returns a fresh array of the same element
                        // type; sort likewise (ascending, value semantics).
                        // insert/remove/concat return a NEW array too.
                        "slice" | "sort" | "insert" | "remove" | "concat" => array_ty,
                        // first/last return the element type.
                        "first" | "last" => match array_ty {
                            ValueType::Array(code) => ARRAY_ELEMS[code],
                            _ => ValueType::Int,
                        },
                        _ => array_ty,
                    };
                    let targets = self.builder.call(
                        callee,
                        arg_ids,
                        vec![result_ty],
                        *callee_span,
                    );
                    self.last_call_targets = targets.clone();
                    return targets[0];
                }
                let mut arg_ids: Vec<ValueId> = Vec::new();
                let expected = self.fn_params.get(callee);
                for (arg, kind) in args.iter().zip(expected.unwrap_or(&Vec::new())) {
                    match kind {
                        ParamKind::Struct => self.expand_struct_arg(arg, &mut arg_ids),
                        ParamKind::Base(ty, borrowed) => {
                            let value_id = self.lower_expr(arg);
                            // A heap-owning argument is owned by the callee
                            // (it drops its parameter at exit), so the caller
                            // hands over a unique copy — a shared binding's
                            // buffer would be freed twice. Fresh allocations
                            // (str_copy results, fresh arrays) pass through.
                            // A borrowed parameter (&T, M36a) keeps caller
                            // ownership: pass the binding as-is, no copy.
                            if Self::ty_is_heap(ty) && !borrowed && !Self::is_str_copy_call(arg) {
                                let owned = self.owning_copy(value_id, expr.span());
                                arg_ids.push(owned);
                            } else {
                                arg_ids.push(value_id);
                            }
                        }
                    }
                }
                // Callee not in `fn_params` (a builtin): lower normally.
                for arg in args.iter().skip(expected.map_or(0, Vec::len)) {
                    arg_ids.push(self.lower_expr(arg));
                }
                // `abs` is overloaded: the result follows the argument
                // (Float overload via llvm.fabs, Int otherwise).
                let rets = if callee == "abs" {
                    vec![arg_ids
                        .first()
                        .map(|id| self.builder.value_type(*id))
                        .unwrap_or(ValueType::Int)]
                } else {
                    self.signatures
                        .get(callee)
                        .cloned()
                        .unwrap_or_else(|| vec![ValueType::Unit])
                };
                if self.signatures.contains_key(callee) {
                    let targets = self.builder.call(callee, arg_ids, rets, *callee_span);
                    // Multi-target calls return a struct field-wise; remember
                    // the targets so `let p = make()`, `return make()`, and
                    // `make().x` can consume them.
                    self.last_call_targets = targets.clone();
                    if targets.len() == 1 {
                        targets[0]
                    } else {
                        targets[targets.len() - 1]
                    }
                } else {
                    self.error(
                        "E0704",
                        format!("call to unknown function `{callee}`"),
                        *callee_span,
                    );
                    self.builder.constant(Constant::Unit, *callee_span)
                }
            }
            ExprKind::MethodCall {
                receiver,
                method,
                method_span,
                args,
                ..
            } => {
                // `recv.method(args)` runs `Type__method` with the receiver's
                // flattened fields as the leading arguments (field-wise copy:
                // the receiver keeps its owner).
                let desugared = match self.receiver_type(receiver) {
                    Some(type_name) => format!("{}__{}", type_name, method),
                    None => {
                        self.error(
                            "E0704",
                            "method call on a value whose type is not tracked".to_string(),
                            *method_span,
                        );
                        return self.builder.constant(Constant::Unit, *method_span);
                    }
                };
                let mut arg_ids: Vec<ValueId> = Vec::new();
                match receiver.kind.as_ref() {
                    ExprKind::Ident { name, span: name_span } => {
                        if let Some(fields) = self.struct_fields_of(name) {
                            let fields = fields.to_vec();
                            for (field, _) in &fields {
                                let qualified = format!("{name}.{field}");
                                match self.lookup(&qualified) {
                                    Some(slot) => {
                                        arg_ids.push(self.builder.load(slot, *name_span));
                                    }
                                    None => {
                                        self.error(
                                            "E0704",
                                            format!("read of unknown slot `{qualified}`"),
                                            *name_span,
                                        );
                                    }
                                }
                            }
                        } else if let Some(slot) = self.lookup(name) {
                            arg_ids.push(self.builder.load(slot, *name_span));
                        } else {
                            self.error(
                                "E0704",
                                format!("read of unknown slot `{name}`"),
                                *name_span,
                            );
                        }
                    }
                    _ => {
                        self.lower_expr(receiver);
                        arg_ids.extend(self.last_call_targets.iter().copied());
                    }
                }
                for arg in args {
                    arg_ids.push(self.lower_expr(arg));
                }
                let rets = self
                    .signatures
                    .get(&desugared)
                    .cloned()
                    .unwrap_or_else(|| vec![ValueType::Unit]);
                if self.signatures.contains_key(&desugared) {
                    let targets = self.builder.call(&desugared, arg_ids, rets, *method_span);
                    self.last_call_targets = targets.clone();
                    if targets.len() == 1 {
                        targets[0]
                    } else {
                        targets[targets.len() - 1]
                    }
                } else {
                    self.error(
                        "E0704",
                        format!("call to unknown method `{desugared}`"),
                        *method_span,
                    );
                    self.builder.constant(Constant::Unit, *method_span)
                }
            }
            ExprKind::Field {
                target,
                field,
                field_span,
                span,
            } => {
                // `make().x`: the call returns this struct field-wise; lower
                // it, then pick the target for `field`.
                if let ExprKind::Call { callee, .. } = target.kind.as_ref() {
                    if self.ret_structs.contains_key(callee) {
                        self.lower_expr(target);
                        if let Some(struct_name) = self.ret_structs.get(callee) {
                            if let Some(fields) = self.structs.get(struct_name) {
                                if let Some(index) = fields.iter().position(|(f, _)| f == field) {
                                    if let Some(value) = self.last_call_targets.get(index) {
                                        return *value;
                                    }
                                }
                            }
                        }
                    }
                }
                // Flattened structs: `p.x` reads the slot named `p.x`.
                let slot = self.lower_field_slot(target, field, *field_span);
                match slot {
                    Some(slot) => self.builder.load(slot, *field_span),
                    None => self.builder.constant(Constant::Unit, *span),
                }
            }
            ExprKind::StructLiteral { fields, .. } => {
                // Each field expression is lowered for its effects; the value
                // itself is dropped (struct values live only in slots).
                let mut last = self.builder.constant(Constant::Unit, expr.span());
                for (_, _, value) in fields {
                    last = self.lower_expr(value);
                }
                last
            }
            ExprKind::FieldAssign {
                target_name,
                target_name_span,
                field,
                field_span,
                value,
                ..
            } => {
                let value_id = self.lower_expr(value);
                let qualified = format!("{target_name}.{field}");
                match self.lookup(&qualified) {
                    Some(slot) => {
                        // String fields are copied in; the field's slot owns
                        // its buffer uniquely. Copy BEFORE dropping the old
                        // buffer: the incoming value may read the field
                        // being overwritten (`p.name = p.name`).
                        let owned = self.owning_copy(value_id, *field_span);
                        if self.function_slot_is_heap(slot) {
                            let old = self.builder.load(slot, *field_span);
                            self.builder.drop(old, *field_span);
                        }
                        self.builder.store(slot, owned, *field_span);
                    }
                    None => self.error(
                        "E0704",
                        format!("assignment to unknown slot `{qualified}`"),
                        *target_name_span,
                    ),
                }
                value_id
            }
            ExprKind::Group { inner, .. } => self.lower_expr(inner),
            // Array literal: a builtin call `__arr_new`, one argument per
            // element, one Array handle out. The result's element code comes
            // from the first element's type (the checker enforced agreement).
            ExprKind::Array { elements, span } => {
                let mut arg_ids = Vec::with_capacity(elements.len());
                for element in elements {
                    arg_ids.push(self.lower_expr(element));
                }
                let element = arg_ids
                    .first()
                    .map(|id| self.builder.value_type(*id))
                    .unwrap_or(kyro_interpreter::ValueType::Int);
                let code = ARRAY_ELEMS
                    .iter()
                    .position(|elem| *elem == element)
                    .unwrap_or(0);
                let targets = self.builder.call(
                    "__arr_new",
                    arg_ids,
                    vec![ValueType::Array(code)],
                    *span,
                );
                self.last_call_targets = targets.clone();
                targets[0]
            }
            // Index read `arr[i]`: a builtin call `__arr_get(arr, i)`; the
            // element type comes from the array value's element code.
            ExprKind::Index { target, index, span } => {
                let arr = self.lower_expr(target);
                let i = self.lower_expr(index);
                let element = match self.builder.value_type(arr) {
                    ValueType::Array(code) => ARRAY_ELEMS[code],
                    _ => ValueType::Unit,
                };
                let targets = self
                    .builder
                    .call("__arr_get", vec![arr, i], vec![element], *span);
                self.last_call_targets = targets.clone();
                targets[0]
            }
            // Variant constructors come through Ident/Call for plain enums;
            // the dedicated Constructor node is reserved for M10b payloads.
            ExprKind::Constructor { enum_name, .. } => {
                self.error(
                    "E0704",
                    format!("constructor for `{enum_name}` is not supported by the IR yet"),
                    expr.span(),
                );
                self.builder.constant(Constant::Unit, expr.span())
            }
            ExprKind::Match { target, arms, .. } => self.lower_match(target, arms),
        }
    }

    /// Resolve the slot for a field read `target.field`, supporting only the
    /// flattened form `name.field` (nested reads `a.b.c` chain through this).
    fn lower_field_slot(&mut self, target: &Expr, field: &str, span: Span) -> Option<SlotId> {
        match target.kind.as_ref() {
            ExprKind::Ident { name, .. } => {
                let qualified = format!("{name}.{field}");
                match self.lookup(&qualified) {
                    Some(slot) => Some(slot),
                    None => {
                        self.error(
                            "E0704",
                            format!("read of unknown slot `{qualified}`"),
                            span,
                        );
                        None
                    }
                }
            }
            ExprKind::Field {
                target: inner,
                field: outer_field,
                ..
            } => {
                // `a.b.c` -> inner target is `a.b`; resolve recursively.
                let _ = outer_field;
                self.lower_field_slot(inner, field, span)
            }
            _ => {
                self.error(
                    "E0704",
                    "field access is only supported on named variables".to_string(),
                    span,
                );
                None
            }
        }
    }

    /// Lower a struct argument into one value per field, in field order:
    /// a literal contributes its field values; a variable contributes loads
    /// of its flattened `{name}.{field}` slots; a struct-returning call
    /// contributes its per-field call targets.
    fn expand_struct_arg(&mut self, arg: &Expr, out: &mut Vec<ValueId>) {
        if let Some(fields) = struct_literal_fields(arg) {
            for (_, _, value) in fields {
                let value_id = self.lower_expr(value);
                out.push(self.owning_copy(value_id, arg.span()));
            }
            return;
        }
        if let ExprKind::Call { callee, span, .. } = arg.kind.as_ref() {
            // An enum constructor contributes tag + active payloads; the
            // remaining (inactive) layout slots are zeroed so the argument
            // count matches the callee's flattened parameter list.
            if let Some(info) = self.variants.get(callee) {
                if !info.payload_types.is_empty() {
                    let fields = self
                        .structs
                        .get(&info.enum_name)
                        .cloned()
                        .unwrap_or_default();
                    self.lower_expr(arg);
                    let produced = self.last_call_targets.clone();
                    for (index, (_, field_ty)) in fields.iter().enumerate() {
                        match produced.get(index) {
                            Some(value) => {
                                // Payload registers may alias the argument's
                                // binding buffer; the callee drops its Str
                                // params, so hand over unique copies.
                                let value_id = self.owning_copy(*value, *span);
                                out.push(value_id)
                            }
                            None => out.push(
                                self.builder
                                    .constant(Constant::zero(*field_ty), *span),
                            ),
                        }
                    }
                    return;
                }
            }
            self.lower_expr(arg);
            out.extend(self.last_call_targets.iter().copied());
            return;
        }
        if let ExprKind::Ident { name, span } = arg.kind.as_ref() {
            // A flattened binding, or a bare zero-payload variant of a
            // payload enum (`area(Point)`): both contribute one value per
            // layout field.
            let fields = match self.struct_fields_of(name) {
                Some(fields) => Some(fields.to_vec()),
                None => self.variants.get(name).and_then(|info| {
                    if info.payload_types.is_empty() {
                        self.structs.get(&info.enum_name).cloned()
                    } else {
                        None
                    }
                }),
            };
            if let Some(fields) = fields {
                if let Some(values) = self.flattened_source_fields(name, &fields, *span) {
                    // Field loads alias the source's slots; the callee owns
                    // (and drops) its String parameters, so copy each one.
                    for (_, value_id) in fields.iter().zip(values) {
                        let value_id = self.owning_copy(value_id, *span);
                        out.push(value_id);
                    }
                    return;
                }
            }
        }
        out.push(self.lower_expr(arg));
    }

    /// Field list of the struct type a binding holds, if it is a flattened
    /// struct binding.
    fn struct_fields_of(&self, name: &str) -> Option<&[(String, ValueType)]> {
        let struct_name = self
            .struct_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .or_else(|| self.struct_scopes.first().and_then(|s| s.get(name)))?;
        self.structs
            .get(struct_name)
            .map(|fields| fields.as_slice())
    }

    /// The impl type a method call's receiver resolves to (M11). The checker
    /// already validated the method exists; this only recovers the TYPE name
    /// for the desugared `Type__method` callee: a flattened binding names its
    /// type through `struct_scopes` (structs, payload enums, and plain enums
    /// all register there); a call result names it through `ret_structs`.
    fn receiver_type(&self, receiver: &Expr) -> Option<String> {
        if let ExprKind::Ident { name, .. } = receiver.kind.as_ref() {
            if let Some(type_name) = self
                .struct_scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(name))
                .or_else(|| self.struct_scopes.first().and_then(|s| s.get(name)))
            {
                return Some(type_name.clone());
            }
        }
        if let ExprKind::Call { callee, .. } = receiver.kind.as_ref() {
            if let Some(type_name) = self.ret_structs.get(callee) {
                return Some(type_name.clone());
            }
        }
        None
    }

    /// Values of a flattened enum/struct source used field-by-field: a bare
    /// zero-payload variant name of a payload enum contributes its tag
    /// followed by zeroed payload slots; any other binding contributes
    /// loads of its `{name}.{field}` slots. `None` when the source is not a
    /// flattened value at all.
    fn flattened_source_fields(
        &mut self,
        src: &str,
        fields: &[(String, ValueType)],
        span: Span,
    ) -> Option<Vec<ValueId>> {
        if let Some(info) = self.variants.get(src) {
            if info.payload_types.is_empty() && self.structs.contains_key(&info.enum_name) {
                let mut values = vec![self.builder.constant(Constant::Int(info.tag as i64), span)];
                for (_, field_ty) in fields.iter().skip(1) {
                    values.push(self.builder.constant(Constant::zero(*field_ty), span));
                }
                return Some(values);
            }
        }
        if self.struct_scopes.iter().rev().any(|scope| scope.contains_key(src)) {
            let mut values = Vec::new();
            for (field, _) in fields {
                let qualified = format!("{src}.{field}");
                match self.lookup(&qualified) {
                    Some(slot) => values.push(self.builder.load(slot, span)),
                    None => {
                        self.error(
                            "E0704",
                            format!("read of unknown slot `{qualified}`"),
                            span,
                        );
                        values.push(self.builder.constant(Constant::Unit, span));
                    }
                }
            }
            return Some(values);
        }
        None
    }

    /// The PLAIN-enum type behind a `let`, if any: an annotation naming an
    /// enum with no flattened layout, a bare zero-payload variant, or a call
    /// to a plain-enum-returning function. Plain enums keep the single-tag
    /// representation (no `structs` entry), but their bindings must still
    /// resolve as method receivers (M11), so `Stmt::Let` registers the type
    /// name in `struct_scopes`.
    fn enum_type_of_let(&self, ty: &Option<TypeExpr>, value: &Expr) -> Option<String> {
        if let Some(annotated) = ty {
            let is_plain_enum = self
                .variants
                .values()
                .any(|info| info.enum_name == annotated.name)
                && !self.structs.contains_key(&annotated.name);
            if is_plain_enum {
                return Some(annotated.name.clone());
            }
        }
        match value.kind.as_ref() {
            ExprKind::Ident { name, .. } => {
                let info = self.variants.get(name)?;
                if info.payload_types.is_empty() && !self.structs.contains_key(&info.enum_name)
                {
                    Some(info.enum_name.clone())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Declare a flattened struct binding: one slot per field, plus the
    /// struct-scoped mapping name -> struct name.
    fn declare_struct_binding(
        &mut self,
        name: &str,
        struct_name: &str,
        values: Vec<(String, ValueType, ValueId)>,
        mutable: bool,
        span: Span,
    ) {
        for (field, field_ty, value_id) in values {
            let qualified = format!("{name}.{field}");
            let slot = self.builder.add_slot(&qualified, field_ty, mutable, span);
            // String fields get a unique copy (the constructor call's raw
            // payload registers may alias the argument's binding buffer).
            let value_id = self.owning_copy(value_id, span);
            self.builder.store(slot, value_id, span);
            self.declare(&qualified, slot);
            // Deep ownership (M35b/M35c): the field slot owns its storage
            // uniquely (String buffer or array table), so it drops at scope
            // exit like a String binding.
            if Self::ty_is_heap(&field_ty) {
                if let Some(scope) = self.drop_scopes.last_mut() {
                    scope.push((qualified, slot));
                }
            }
        }
        if let Some(scope) = self.struct_scopes.last_mut() {
            scope.insert(name.to_string(), struct_name.to_string());
        }
    }

    /// Determine the struct type behind a `let`: an explicit struct
    /// annotation, a literal's struct name, or another struct binding.
    fn struct_type_of_let(
        &self,
        ty: &Option<TypeExpr>,
        value: &Expr,
    ) -> Option<String> {
        if let Some(annotated) = ty {
            if self.structs.contains_key(&annotated.name) {
                return Some(annotated.name.clone());
            }
        }
        if let ExprKind::StructLiteral { struct_name, .. } = value.kind.as_ref() {
            if self.structs.contains_key(struct_name) {
                return Some(struct_name.clone());
            }
        }
        if let ExprKind::Call { callee, .. } = value.kind.as_ref() {
            if let Some(struct_name) = self.ret_structs.get(callee) {
                return Some(struct_name.clone());
            }
            // A payload-variant constructor builds the enum's flattened
            // layout (`let s = Circle(2.0)`).
            if let Some(info) = self.variants.get(callee) {
                if !info.payload_types.is_empty() {
                    return Some(info.enum_name.clone());
                }
            }
        }
        if let ExprKind::Ident { name, .. } = value.kind.as_ref() {
            // A bare zero-payload variant of a payload enum carries the
            // whole flattened layout (`let s = Point`).
            if let Some(info) = self.variants.get(name) {
                if info.payload_types.is_empty() && self.structs.contains_key(&info.enum_name) {
                    return Some(info.enum_name.clone());
                }
            }
            if self.struct_scopes.iter().rev().any(|scope| scope.contains_key(name)) {
                return self
                    .struct_scopes
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(name))
                    .cloned();
            }
        }
        None
    }

    fn declare(&mut self, name: &str, slot: SlotId) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), slot);
        }
    }

    /// Whether `slot` holds a heap-owning value (a String buffer or an
    /// array table) that is uniquely owned and drops at scope exit.
    fn function_slot_is_heap(&self, slot: SlotId) -> bool {
        self.builder
            .function
            .slots
            .get(slot.0)
            .map(|s| Self::ty_is_heap(&s.ty))
            .unwrap_or(false)
    }

    /// Whether `ty` is a heap-owning type (String buffer or array table).
    fn ty_is_heap(ty: &ValueType) -> bool {
        ty == &ValueType::Str || matches!(ty, ValueType::Array(_))
    }

    /// Whether `value` is a register of type String (heap-owning).
    fn value_is_str(&self, value: ValueId) -> bool {
        self.builder.value_type(value) == ValueType::Str
    }

    /// A value crossing into storage that outlives its binding (an array
    /// element, a struct field, a user-call parameter) must be a UNIQUE
    /// copy: the destination's owner will free it while the source binding
    /// still drops its own. A fresh `str_copy` result passes through
    /// unchanged (already a fresh allocation). Non-heap values pass
    /// through untouched. Array copies are SHALLOW: element buffers are
    /// shared bump-arena data (sort/push/concat memcpy element pointers
    /// into fresh tables), so copying the table header is enough.
    fn owning_copy(&mut self, value: ValueId, span: Span) -> ValueId {
        let ty = self.builder.value_type(value);
        if !Self::ty_is_heap(&ty) {
            return value;
        }
        let callee = if ty == ValueType::Str {
            "str_copy"
        } else {
            "arr_copy"
        };
        let owned = self.builder.call(callee, vec![value], vec![ty], span);
        owned[0]
    }

    /// True when `expr` is a call whose result is already a fresh owned
    /// allocation (`str_copy`, or a fresh array table: a literal, `split`,
    /// or a value-returning array builtin — none of which alias a binding).
    /// Re-copying these is harmless but wasted work.
    fn is_str_copy_call(expr: &Expr) -> bool {
        match expr.kind.as_ref() {
            ExprKind::Call { callee, .. } => {
                callee == "str_copy"
                    || callee == "__arr_new"
                    || callee == "split"
                    || callee == "push"
                    || callee == "set"
                    || callee == "slice"
                    || callee == "sort"
                    || callee == "reverse"
                    || callee == "insert"
                    || callee == "remove"
                    || callee == "concat"
            }
            // An array literal is a fresh __arr_new call.
            ExprKind::Array { .. } => true,
            _ => false,
        }
    }

    fn lookup(&self, name: &str) -> Option<SlotId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(code, message, span));
    }
}
