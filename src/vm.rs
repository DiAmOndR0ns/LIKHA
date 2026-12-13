use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::rc::Rc;

use crate::ast::{BinaryOp, UnaryOp};
use crate::bytecode::{BytecodeModule, Constant, Instruction};
use crate::interpreter::RuntimeError;
use crate::runtime;
use crate::value::{Builtin, ClosureValue, UpvalueRef, UpvalueState, Value};

const MAX_VM_FRAMES: usize = 256;

struct CallFrame {
    closure: Rc<ClosureValue>,
    ip: usize,
    base: usize,
}

#[derive(Debug, Clone, Copy)]
struct TryHandler {
    frame_index: usize,
    catch_ip: usize,
    stack_depth: usize,
}

pub struct Vm<W: Write = io::Stdout> {
    stack: Vec<Value>,
    frames: Vec<CallFrame>,
    globals: HashMap<String, Value>,
    open_upvalues: Vec<UpvalueRef>,
    try_handlers: Vec<TryHandler>,
    output: W,
    input: Box<dyn BufRead>,
}

impl Vm<io::Stdout> {
    pub fn new() -> Self {
        Self::with_writer(io::stdout())
    }
}

impl Default for Vm<io::Stdout> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Write> Vm<W> {
    pub fn with_writer(output: W) -> Self {
        Self::with_io(Box::new(BufReader::new(io::stdin())), output)
    }

    pub fn with_io(input: Box<dyn BufRead>, output: W) -> Self {
        let mut globals = HashMap::new();
        for &builtin in Builtin::all() {
            globals.insert(builtin.name().to_string(), Value::Builtin(builtin));
        }

        Self {
            stack: Vec::with_capacity(256),
            frames: Vec::with_capacity(64),
            globals,
            open_upvalues: Vec::new(),
            try_handlers: Vec::new(),
            output,
            input,
        }
    }

    pub fn run(&mut self, module: &BytecodeModule) -> Result<Value, RuntimeError> {
        module.validate().map_err(|e| RuntimeError {
            message: e.to_string(),
            line: 1,
            column: 1,
        })?;

        self.stack.clear();
        self.frames.clear();
        self.open_upvalues.clear();
        self.try_handlers.clear();

        let main_closure = Rc::new(ClosureValue {
            chunk: Rc::new(module.main.clone()),
            upvalues: Vec::new(),
        });
        self.frames.push(CallFrame {
            closure: main_closure,
            ip: 0,
            base: 0,
        });

        loop {
            match self.step() {
                Ok(Some(ret_val)) => return Ok(ret_val),
                Ok(None) => {}
                Err(err) => {
                    if let Some(handler) = self.try_handlers.pop() {
                        self.frames.truncate(handler.frame_index + 1);
                        self.close_upvalues_from(handler.stack_depth);
                        self.stack.truncate(handler.stack_depth);
                        self.stack.push(Value::String(err.message));
                        self.frames[handler.frame_index].ip = handler.catch_ip;
                    } else {
                        return Err(err);
                    }
                }
            }
        }
    }

    fn step(&mut self) -> Result<Option<Value>, RuntimeError> {
        let frame_idx = self.frames.len() - 1;
        let ip = self.frames[frame_idx].ip;
        let base = self.frames[frame_idx].base;
        let closure = Rc::clone(&self.frames[frame_idx].closure);
        let chunk = &closure.chunk;

        let inst = chunk.instructions[ip];
        let span = chunk.spans[ip];
        let (line, column) = (span.line as usize, span.column as usize);
        self.frames[frame_idx].ip = ip + 1;

        match inst {
            Instruction::LoadConst(idx) => {
                let val = constant_to_value(&chunk.constants[idx as usize]);
                self.stack.push(val);
            }
            Instruction::LoadNull => self.stack.push(Value::Null),
            Instruction::LoadTrue => self.stack.push(Value::Bool(true)),
            Instruction::LoadFalse => self.stack.push(Value::Bool(false)),
            Instruction::Pop => {
                self.pop(line, column)?;
            }
            Instruction::PopN(n) => {
                let n = n as usize;
                let new_len = self.stack.len().saturating_sub(n);
                self.stack.truncate(new_len);
            }
            Instruction::Dup => {
                let top = self.peek(0, line, column)?.clone();
                self.stack.push(top);
            }
            Instruction::Dup2 => {
                let a = self.peek(1, line, column)?.clone();
                let b = self.peek(0, line, column)?.clone();
                self.stack.push(a);
                self.stack.push(b);
            }
            Instruction::LoadLocal(slot) => {
                let val = self.stack[base + slot as usize].clone();
                self.stack.push(val);
            }
            Instruction::StoreLocal(slot) => {
                let val = self.pop(line, column)?;
                self.stack[base + slot as usize] = val;
            }
            Instruction::LoadUpvalue(idx) => {
                let uv = &closure.upvalues[idx as usize];
                let val = match &*uv.borrow() {
                    UpvalueState::Open(stack_idx) => self.stack[*stack_idx].clone(),
                    UpvalueState::Closed(v) => v.clone(),
                };
                self.stack.push(val);
            }
            Instruction::StoreUpvalue(idx) => {
                let val = self.pop(line, column)?;
                let uv = &closure.upvalues[idx as usize];
                let mut state = uv.borrow_mut();
                match &mut *state {
                    UpvalueState::Open(stack_idx) => self.stack[*stack_idx] = val,
                    UpvalueState::Closed(slot) => *slot = val,
                }
            }
            Instruction::CloseUpvalue => {
                let top_idx = self.stack.len().saturating_sub(1);
                self.close_upvalues_from(top_idx);
                self.stack.pop();
            }
            Instruction::DefineGlobal(idx) => {
                let name = expect_const_name(&chunk.constants[idx as usize]);
                let val = self.pop(line, column)?;
                self.globals.insert(name.to_string(), val);
            }
            Instruction::LoadGlobal(idx) => {
                let name = expect_const_name(&chunk.constants[idx as usize]);
                let val = self
                    .globals
                    .get(name)
                    .cloned()
                    .ok_or_else(|| RuntimeError {
                        message: format!("Undefined variable '{}'.", name),
                        line,
                        column,
                    })?;
                self.stack.push(val);
            }
            Instruction::StoreGlobal(idx) => {
                let name = expect_const_name(&chunk.constants[idx as usize]);
                let val = self.pop(line, column)?;
                if let Some(slot) = self.globals.get_mut(name) {
                    *slot = val;
                } else {
                    return Err(RuntimeError {
                        message: format!("Undefined variable '{}'.", name),
                        line,
                        column,
                    });
                }
            }
            Instruction::Add => self.binary_op(BinaryOp::Add, line, column)?,
            Instruction::Sub => self.binary_op(BinaryOp::Sub, line, column)?,
            Instruction::Mul => self.binary_op(BinaryOp::Mul, line, column)?,
            Instruction::Div => self.binary_op(BinaryOp::Div, line, column)?,
            Instruction::Mod => self.binary_op(BinaryOp::Mod, line, column)?,
            Instruction::Equal => self.binary_op(BinaryOp::EqualEqual, line, column)?,
            Instruction::NotEqual => self.binary_op(BinaryOp::BangEqual, line, column)?,
            Instruction::Less => self.binary_op(BinaryOp::Less, line, column)?,
            Instruction::LessEqual => self.binary_op(BinaryOp::LessEqual, line, column)?,
            Instruction::Greater => self.binary_op(BinaryOp::Greater, line, column)?,
            Instruction::GreaterEqual => self.binary_op(BinaryOp::GreaterEqual, line, column)?,
            Instruction::In => self.binary_op(BinaryOp::In, line, column)?,
            Instruction::Negate => {
                let val = self.pop(line, column)?;
                let res = runtime::eval_unary(UnaryOp::Negate, val, line, column)?;
                self.stack.push(res);
            }
            Instruction::Not => {
                let val = self.pop(line, column)?;
                let res = runtime::eval_unary(UnaryOp::Not, val, line, column)?;
                self.stack.push(res);
            }
            Instruction::BuildList(n) => {
                let n = n as usize;
                let start = self.stack.len() - n;
                let items: Vec<Value> = self.stack.drain(start..).collect();
                self.stack.push(Value::new_list(items));
            }
            Instruction::BuildDict(n) => {
                let n = n as usize;
                let start = self.stack.len() - (n * 2);
                let flat: Vec<Value> = self.stack.drain(start..).collect();
                let mut entries: Vec<(String, Value)> = Vec::with_capacity(n);
                let mut iter = flat.into_iter();
                while let (Some(k_val), Some(v_val)) = (iter.next(), iter.next()) {
                    let key = match k_val {
                        Value::String(k) => k,
                        other => {
                            return Err(RuntimeError {
                                message: format!(
                                    "Dictionary keys must be Strings, found {}.",
                                    other.type_name()
                                ),
                                line,
                                column,
                            })
                        }
                    };
                    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
                        *existing = v_val;
                    } else {
                        entries.push((key, v_val));
                    }
                }
                self.stack.push(Value::new_dict(entries));
            }
            Instruction::GetIndex => {
                let index = self.pop(line, column)?;
                let target = self.pop(line, column)?;
                let val = runtime::get_index(target, index, line, column)?;
                self.stack.push(val);
            }
            Instruction::SetIndex => {
                let value = self.pop(line, column)?;
                let index = self.pop(line, column)?;
                let target = self.pop(line, column)?;
                runtime::set_index(target, index, value, line, column)?;
            }
            Instruction::Jump(target) => {
                self.frames[frame_idx].ip = target as usize;
            }
            Instruction::JumpIfFalse(target) => {
                let cond = self.pop(line, column)?;
                if !cond.is_truthy() {
                    self.frames[frame_idx].ip = target as usize;
                }
            }
            Instruction::JumpIfFalsePeek(target) => {
                let cond = self.peek(0, line, column)?;
                if !cond.is_truthy() {
                    self.frames[frame_idx].ip = target as usize;
                }
            }
            Instruction::JumpIfTruePeek(target) => {
                let cond = self.peek(0, line, column)?;
                if cond.is_truthy() {
                    self.frames[frame_idx].ip = target as usize;
                }
            }
            Instruction::MakeIter => {
                let iterable = self.pop(line, column)?;
                let items = runtime::make_iterable_items(iterable, line, column)?;
                self.stack.push(Value::new_list(items));
            }
            Instruction::IterNext {
                list_slot,
                idx_slot,
                exit_target,
            } => {
                let idx = match &self.stack[base + idx_slot as usize] {
                    Value::Number(n) => *n as usize,
                    _ => 0,
                };
                let next_item = match &self.stack[base + list_slot as usize] {
                    Value::List(items) => items.borrow().get(idx).cloned(),
                    _ => None,
                };
                if let Some(item) = next_item {
                    self.stack[base + idx_slot as usize] = Value::Number((idx + 1) as f64);
                    self.stack.push(item);
                } else {
                    self.frames[frame_idx].ip = exit_target as usize;
                }
            }
            Instruction::Closure(idx) => {
                let func_chunk = match &chunk.constants[idx as usize] {
                    Constant::Function(c) => c.clone(),
                    _ => {
                        return Err(RuntimeError {
                            message: "Corrupt bytecode: expected Function constant for CLOSURE."
                                .to_string(),
                            line,
                            column,
                        })
                    }
                };
                let mut captured = Vec::with_capacity(func_chunk.upvalues.len());
                for uv in &func_chunk.upvalues {
                    if uv.is_local {
                        captured.push(self.capture_upvalue(base + uv.index as usize));
                    } else {
                        captured.push(Rc::clone(&closure.upvalues[uv.index as usize]));
                    }
                }
                self.stack.push(Value::new_closure(ClosureValue {
                    chunk: Rc::new(func_chunk),
                    upvalues: captured,
                }));
            }
            Instruction::Call(argc) => {
                let argc = argc as usize;
                let callee_idx = self.stack.len() - argc - 1;
                let callee = self.stack[callee_idx].clone();
                match callee {
                    Value::Builtin(builtin) => {
                        let args: Vec<Value> = self.stack.drain(callee_idx + 1..).collect();
                        self.stack.pop(); // pop callee
                        let res = runtime::call_builtin(
                            builtin,
                            args,
                            &mut *self.input,
                            &mut self.output,
                            line,
                            column,
                        )?;
                        self.stack.push(res);
                    }
                    Value::Closure(callee_closure) => {
                        if argc != callee_closure.chunk.arity as usize {
                            return Err(RuntimeError {
                                message: format!(
                                    "Function '{}' expects {} argument(s), got {}.",
                                    callee_closure.chunk.name, callee_closure.chunk.arity, argc
                                ),
                                line,
                                column,
                            });
                        }
                        if self.frames.len() >= MAX_VM_FRAMES {
                            return Err(RuntimeError {
                                message: format!(
                                    "Maximum call depth ({}) exceeded while calling '{}'.",
                                    MAX_VM_FRAMES, callee_closure.chunk.name
                                ),
                                line,
                                column,
                            });
                        }
                        self.frames.push(CallFrame {
                            closure: callee_closure,
                            ip: 0,
                            base: callee_idx + 1,
                        });
                    }
                    other => {
                        return Err(RuntimeError {
                            message: format!("Cannot call value of type {}.", other.type_name()),
                            line,
                            column,
                        })
                    }
                }
            }
            Instruction::Return => {
                let ret_val = self.pop(line, column)?;
                let finished = self.frames.pop().expect("call frame underflow");
                self.close_upvalues_from(finished.base);
                if self.frames.is_empty() {
                    self.stack.clear();
                    return Ok(Some(ret_val));
                }
                // Drop locals, arguments, and the callee slot at `finished.base - 1`.
                self.stack.truncate(finished.base - 1);
                self.stack.push(ret_val);
            }
            Instruction::PushTry(target) => {
                self.try_handlers.push(TryHandler {
                    frame_index: frame_idx,
                    catch_ip: target as usize,
                    stack_depth: self.stack.len(),
                });
            }
            Instruction::PopTry => {
                self.try_handlers.pop();
            }
            Instruction::Print => {
                let val = self.pop(line, column)?;
                writeln!(self.output, "{}", val).map_err(|err| RuntimeError {
                    message: format!("Failed to write output: {}", err),
                    line,
                    column,
                })?;
            }
        }

        Ok(None)
    }

    fn binary_op(&mut self, op: BinaryOp, line: usize, column: usize) -> Result<(), RuntimeError> {
        let right = self.pop(line, column)?;
        let left = self.pop(line, column)?;
        let res = runtime::eval_binary(op, left, right, line, column)?;
        self.stack.push(res);
        Ok(())
    }

    fn pop(&mut self, line: usize, column: usize) -> Result<Value, RuntimeError> {
        self.stack.pop().ok_or_else(|| RuntimeError {
            message: "VM stack underflow.".to_string(),
            line,
            column,
        })
    }

    fn peek(&self, distance: usize, line: usize, column: usize) -> Result<&Value, RuntimeError> {
        let len = self.stack.len();
        if distance >= len {
            return Err(RuntimeError {
                message: "VM stack underflow.".to_string(),
                line,
                column,
            });
        }
        Ok(&self.stack[len - 1 - distance])
    }

    fn capture_upvalue(&mut self, stack_idx: usize) -> UpvalueRef {
        for uv in &self.open_upvalues {
            if matches!(*uv.borrow(), UpvalueState::Open(idx) if idx == stack_idx) {
                return Rc::clone(uv);
            }
        }
        let cell = Rc::new(RefCell::new(UpvalueState::Open(stack_idx)));
        self.open_upvalues.push(Rc::clone(&cell));
        cell
    }

    fn close_upvalues_from(&mut self, min_slot: usize) {
        let stack = &self.stack;
        self.open_upvalues.retain(|uv| {
            let mut state = uv.borrow_mut();
            if let UpvalueState::Open(idx) = *state {
                if idx >= min_slot {
                    *state = UpvalueState::Closed(stack[idx].clone());
                    return false;
                }
            }
            true
        });
    }
}

fn constant_to_value(constant: &Constant) -> Value {
    match constant {
        Constant::Null => Value::Null,
        Constant::Bool(b) => Value::Bool(*b),
        Constant::Number(n) => Value::Number(*n),
        Constant::String(s) => Value::String(s.clone()),
        Constant::Function(chunk) => Value::new_closure(ClosureValue {
            chunk: Rc::new(chunk.clone()),
            upvalues: Vec::new(),
        }),
    }
}

fn expect_const_name(constant: &Constant) -> &str {
    match constant {
        Constant::String(s) => s.as_str(),
        _ => panic!("validated bytecode guarantees global name constant is a String"),
    }
}
