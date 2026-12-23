//! A temporary evaluator over Kyro IR.
//!
//! It exists so the lowering can be tested against the AST interpreter on
//! real programs. It will be replaced by native code generation; it is not
//! optimized and must not become a supported execution path.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use kyro_diagnostics::{Diagnostic, Span};
use kyro_interpreter::{apply_binary, apply_unary, Value};

use crate::{BlockId, Instruction, Module, Terminator};

pub struct RunOutput {
    pub output: String,
    pub error: Option<Diagnostic>,
}

pub const MAX_CALL_DEPTH: usize = 512;
const INTERPRETER_STACK_SIZE: usize = 32 * 1024 * 1024;

/// Execute an IR module. Mirrors `kyro_interpreter::run` so outputs can be
/// compared one to one.
pub fn run(module: &Module) -> RunOutput {
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new()
            .name("kyro-ir-evaluator".to_string())
            .stack_size(INTERPRETER_STACK_SIZE);
        match builder.spawn_scoped(scope, || run_on_current_thread(module)) {
            Ok(handle) => handle.join().unwrap_or_else(|_| RunOutput {
                output: String::new(),
                error: Some(Diagnostic::global(
                    "E0600",
                    "the IR evaluator stopped unexpectedly",
                )),
            }),
            Err(error) => RunOutput {
                output: String::new(),
                error: Some(Diagnostic::global(
                    "E0600",
                    format!("cannot start IR evaluator thread: {error}"),
                )),
            },
        }
    })
}

fn run_on_current_thread(module: &Module) -> RunOutput {
    let mut functions: HashMap<&str, &crate::Function> = HashMap::new();
    for function in &module.functions {
        functions.insert(function.name.as_str(), function);
    }

    let Some(main) = functions.get("main").copied() else {
        return RunOutput {
            output: String::new(),
            error: Some(Diagnostic::global("E0500", "no `main` function")),
        };
    };

    let mut machine = Machine {
        functions,
        output: String::new(),
        depth: 0,
    };
    match machine.call(main, Vec::new()) {
        Ok(_) => RunOutput {
            output: machine.output,
            error: None,
        },
        Err(error) => RunOutput {
            output: machine.output,
            error: Some(error),
        },
    }
}

struct Frame {
    slots: Vec<Value>,
}

struct Machine<'a> {
    functions: HashMap<&'a str, &'a crate::Function>,
    output: String,
    depth: usize,
}

enum Flow {
    Return(Vec<Value>),
}

impl<'a> Machine<'a> {
    fn call(&mut self, function: &'a crate::Function, args: Vec<Value>) -> Result<Vec<Value>, Diagnostic> {
        if self.depth >= MAX_CALL_DEPTH {
            return Err(Diagnostic::error(
                "E0600",
                format!(
                    "maximum call depth of {} exceeded while calling `{}`",
                    MAX_CALL_DEPTH, function.name
                ),
                function.name_span,
            )
            .with_help("check for infinite recursion"));
        }

        let mut frame = Frame {
            slots: vec![Value::Unit; function.slots.len()],
        };
        for (param, value) in function.params.iter().zip(args) {
            frame.slots[param.slot.0] = value;
        }

        self.depth += 1;
        let result = self.execute(function, &mut frame);
        self.depth -= 1;
        result.map(|flow| match flow {
            Flow::Return(values) => values,
        })
    }

    fn execute(
        &mut self,
        function: &'a crate::Function,
        frame: &mut Frame,
    ) -> Result<Flow, Diagnostic> {
        // Registers live for the whole call; the IR is linear SSA, so this
        // is enough for all blocks.
        let register_count = function.value_types.len();
        let mut registers: Vec<Value> = vec![Value::Unit; register_count];
        let mut current = BlockId(0);

        loop {
            let Some(block) = function.blocks.get(current.0) else {
                return Err(Diagnostic::error(
                    "E0600",
                    format!("`{}` jumped to a missing block", function.name),
                    function.name_span,
                ));
            };

            for instruction in &block.instructions {
                self.step(frame, &mut registers, instruction)?;
            }

            match block.terminator.as_ref() {
                Some(Terminator::Return { values, .. }) => {
                    return Ok(Flow::Return(
                        values.iter().map(|v| registers[v.0].clone()).collect(),
                    ));
                }
                Some(Terminator::Jump { target }) => {
                    current = *target;
                }
                Some(Terminator::Branch {
                    condition,
                    then_block,
                    else_block,
                    ..
                }) => {
                    let taken = match &registers[condition.0] {
                        Value::Bool(value) => *value,
                        other => {
                            return Err(Diagnostic::error(
                                "E0600",
                                format!(
                                    "branch condition must be `Bool`, found `{}`",
                                    other.type_name()
                                ),
                                function.name_span,
                            ))
                        }
                    };
                    current = if taken { *then_block } else { *else_block };
                }
                None => {
                    return Err(Diagnostic::error(
                        "E0600",
                        format!("`{}` reached a block without a terminator", function.name),
                        function.name_span,
                    ))
                }
            }
        }
    }

    fn step(
        &mut self,
        frame: &mut Frame,
        registers: &mut Vec<Value>,
        instruction: &Instruction,
    ) -> Result<(), Diagnostic> {
        match instruction {
            Instruction::Const { target, value, .. } => {
                registers[target.0] = Value::from(value);
            }
            Instruction::Load { target, source, .. } => {
                registers[target.0] = frame.slots[source.0].clone();
            }
            Instruction::Store { target, value, .. } => {
                frame.slots[target.0] = registers[value.0].clone();
            }
            // Interpreter values are owned/Rc — releasing is automatic.
            Instruction::Drop { .. } => {}
            Instruction::Binary { target, op, lhs, rhs, span } => {
                let left = registers[lhs.0].clone();
                let right = registers[rhs.0].clone();
                registers[target.0] = apply_binary(*op, left, right, *span)?;
            }
            Instruction::Unary { target, op, operand, span } => {
                let value = registers[operand.0].clone();
                registers[target.0] = apply_unary(*op, value, *span)?;
            }
            Instruction::Call { targets, callee, args, span } => {
                let arg_values: Vec<Value> = args.iter().map(|arg| registers[arg.0].clone()).collect();
                let results = self.invoke(callee, arg_values, *span)?;
                for (target, value) in targets.iter().zip(results) {
                    registers[target.0] = value;
                }
            }
        }
        Ok(())
    }

    fn invoke(&mut self, callee: &str, args: Vec<Value>, span: Span) -> Result<Vec<Value>, Diagnostic> {
        if callee == "print" {
            if args.len() != 1 {
                return Err(Diagnostic::error(
                    "E0300",
                    format!("`print` expects 1 argument, found {}", args.len()),
                    span,
                ));
            }
            self.output.push_str(&args[0].display());
            self.output.push('\n');
            return Ok(vec![Value::Unit]);
        }

        // IR-only array builtins (lowered from literals/indexing):
        // __arr_new builds the handle, __arr_get reads bounds-checked.
        if callee == "__arr_new" {
            return Ok(vec![Value::Array(std::rc::Rc::new(args))]);
        }
        // Lowering-internal: bind a literal into owned memory. Interpreter
        // values are already owned (Rc/String) — nothing to do.
        if callee == "str_copy" {
            return Ok(vec![args[0].clone()]);
        }
        // Lowering-internal: a unique array-table handle. Rc clone shares
        // the table, which is exactly the shallow-copy semantics.
        if callee == "arr_copy" {
            return Ok(vec![args[0].clone()]);
        }
        if callee == "__arr_get" {
            let (Value::Array(items), Value::Int(index)) = (&args[0], &args[1]) else {
                return Err(Diagnostic::error(
                    "E0233",
                    format!("`{}` is not indexable; only arrays are", args[0].type_name()),
                    span,
                ));
            };
            let i = *index;
            if i < 0 || i as usize >= items.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("array index {i} out of bounds (length {})", items.len()),
                    span,
                ));
            }
            return Ok(vec![items[i as usize].clone()]);
        }

        if let Some(value) = kyro_interpreter::eval_builtin(callee, &args, span)? {
            return Ok(vec![value]);
        }

        let function = self.functions.get(callee).copied().ok_or_else(|| {
            Diagnostic::error("E0301", format!("`{callee}` is not a function"), span)
        })?;
        self.call(function, args)
    }
}
