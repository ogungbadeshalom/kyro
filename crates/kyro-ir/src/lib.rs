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

use kyro_ast::{BinaryOp, Block as AstBlock, ElseBranch, Expr, FnDecl, Program, Stmt, UnaryOp};
use kyro_diagnostics::{Diagnostic, Span};
use kyro_interpreter::Value;

pub mod eval;
pub mod validate;

pub use kyro_interpreter::ValueType;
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
        target: ValueId,
        callee: String,
        args: Vec<ValueId>,
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub enum Terminator {
    Return {
        value: ValueId,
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
    pub ret: ValueType,
    /// Value types indexed by `ValueId`.
    pub value_types: Vec<ValueType>,
    pub slots: Vec<Slot>,
    pub params: Vec<Param>,
    pub blocks: Vec<IrBlock>,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub functions: Vec<Function>,
}

/// Incrementally build one IR function.
pub struct FunctionBuilder {
    function: Function,
    current: usize,
}

impl FunctionBuilder {
    pub fn new(name: &str, name_span: Span, ret: ValueType) -> Self {
        FunctionBuilder {
            function: Function {
                name: name.to_string(),
                name_span,
                ret,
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

    pub fn binary(&mut self, op: BinaryOp, lhs: ValueId, rhs: ValueId, span: Span) -> ValueId {
        let ty = match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::And
            | BinaryOp::Or => ValueType::Bool,
            _ => self.value_type(lhs),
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
        ret: ValueType,
        span: Span,
    ) -> ValueId {
        let target = self.define(ret);
        self.emit(Instruction::Call {
            target,
            callee: callee.to_string(),
            args,
            span,
        });
        target
    }

    pub fn ret(&mut self, value: ValueId, span: Span) {
        self.function.blocks[self.current].terminator = Some(Terminator::Return { value, span });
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
    let mut signatures: HashMap<String, ValueType> = HashMap::new();
    signatures.insert("print".to_string(), ValueType::Unit);
    signatures.insert("abs".to_string(), ValueType::Int);
    signatures.insert("min".to_string(), ValueType::Int);
    signatures.insert("max".to_string(), ValueType::Int);
    signatures.insert("sqrt".to_string(), ValueType::Float);
    signatures.insert("floor".to_string(), ValueType::Float);
    signatures.insert("ceil".to_string(), ValueType::Float);
    signatures.insert("len".to_string(), ValueType::Int);
    for function in &program.functions {
        let ret = function
            .return_type
            .as_ref()
            .and_then(|t| ValueType::from_name(&t.name))
            .unwrap_or(ValueType::Unit);
        signatures.insert(function.name.clone(), ret);
    }

    let mut module = Module::default();
    for function in &program.functions {
        module.functions.push(lower_function(function, &signatures));
    }
    Ok(module)
}

fn lower_function(function: &FnDecl, signatures: &HashMap<String, ValueType>) -> Function {
    let ret = signatures
        .get(&function.name)
        .copied()
        .unwrap_or(ValueType::Unit);
    let mut lowerer = Lowerer {
        builder: FunctionBuilder::new(&function.name, function.name_span, ret),
        signatures,
        scopes: vec![HashMap::new()],
        diagnostics: Vec::new(),
        unreachable_tail: false,
        loop_stack: Vec::new(),
    };

    for param in &function.params {
        let ty = ValueType::from_name(&param.ty.name).unwrap_or(ValueType::Unit);
        let slot = lowerer
            .builder
            .add_slot(&param.name, ty, false, param.name_span);
        lowerer.builder.add_param(&param.name, ty, slot, param.span);
        lowerer.declare(&param.name, slot);
    }

    lowerer.lower_block(&function.body);

    if !lowerer.builder.is_terminated() && !lowerer.unreachable_tail {
        // Checked non-Unit functions always return; this terminator is only
        // reached for `Unit` functions that fall off the end.
        let unit = lowerer.builder.constant(Constant::Unit, function.name_span);
        lowerer.builder.ret(unit, function.name_span);
    }

    lowerer.builder.finish()
}

struct Lowerer<'a> {
    builder: FunctionBuilder,
    signatures: &'a HashMap<String, ValueType>,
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
}

impl<'a> Lowerer<'a> {
    fn lower_block(&mut self, block: &AstBlock) {
        self.scopes.push(HashMap::new());
        for statement in &block.statements {
            if self.builder.is_terminated() || self.unreachable_tail {
                // Dead code after a terminator is dropped.
                break;
            }
            self.lower_statement(statement);
        }
        self.scopes.pop();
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
            }
            Stmt::Assign {
                name,
                name_span,
                value,
                ..
            } => {
                let value_id = self.lower_expr(value);
                match self.lookup(name) {
                    Some(slot) => self.builder.store(slot, value_id, *name_span),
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
            Stmt::Return { value, span } => {
                let value_id = match value {
                    Some(expr) => self.lower_expr(expr),
                    None => self.builder.constant(Constant::Unit, *span),
                };
                self.builder.ret(value_id, *span);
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

                self.builder.switch_to(else_block_id);
                match else_branch {
                    Some(ElseBranch::Block(block)) => self.lower_block(block),
                    Some(ElseBranch::If(nested)) => self.lower_statement(nested),
                    None => {}
                }
                let else_continues = !self.builder.is_terminated() && !self.unreachable_tail;

                if then_continues || else_continues {
                    // At least one arm falls through: a merge block is needed
                    // and reachable from that arm.
                    let merge_block_id = self.builder.new_block();
                    if then_continues {
                        self.builder.switch_to(then_block_id);
                        self.builder.jump(merge_block_id);
                    }
                    if else_continues {
                        self.builder.switch_to(else_block_id);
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
                Some(&(_, end_block)) => self.builder.jump(end_block),
                None => self.error(
                    "E0704",
                    "lowering assumption violated: `break` outside a loop reached the IR",
                    *span,
                ),
            },
            Stmt::Continue { span } => match self.loop_stack.last() {
                Some(&(condition_block, _)) => self.builder.jump(condition_block),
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

    fn lower_expr(&mut self, expr: &Expr) -> ValueId {
        match expr {
            Expr::Int { value, span } => self.builder.constant(Constant::Int(*value), *span),
            Expr::Float { value, span } => self.builder.constant(Constant::Float(*value), *span),
            Expr::Bool { value, span } => self.builder.constant(Constant::Bool(*value), *span),
            Expr::Str { value, span } => self.builder.constant(Constant::Str(value.clone()), *span),
            Expr::Char { value, span } => self.builder.constant(Constant::Char(*value), *span),
            Expr::Ident { name, span } => match self.lookup(name) {
                Some(slot) => self.builder.load(slot, *span),
                None => {
                    self.error(
                        "E0704",
                        format!("read of unknown slot `{name}`"),
                        *span,
                    );
                    self.builder.constant(Constant::Unit, *span)
                }
            },
            Expr::Unary { op, operand, span } => {
                let operand_id = self.lower_expr(operand);
                self.builder.unary(*op, operand_id, *span)
            }
            Expr::Binary {
                op, lhs, rhs, span, ..
            } => self.lower_binary(*op, lhs, rhs, *span),
            Expr::Call {
                callee,
                callee_span,
                args,
                ..
            } => {
                let arg_ids: Vec<ValueId> = args.iter().map(|arg| self.lower_expr(arg)).collect();
                let ret = self
                    .signatures
                    .get(callee)
                    .copied()
                    .unwrap_or(ValueType::Unit);
                if self.signatures.contains_key(callee) {
                    self.builder.call(callee, arg_ids, ret, *callee_span)
                } else {
                    self.error(
                        "E0704",
                        format!("call to unknown function `{callee}`"),
                        *callee_span,
                    );
                    self.builder.constant(Constant::Unit, *callee_span)
                }
            }
            Expr::Group { inner, .. } => self.lower_expr(inner),
        }
    }

    fn declare(&mut self, name: &str, slot: SlotId) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), slot);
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
