use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, BufRead, BufReader, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::ast::{BinaryOp, UnaryOp};
use crate::bytecode::{BytecodeModule, Constant, Instruction};
use crate::http;
use crate::interpreter::RuntimeError;
use crate::runtime::{self, MAX_CALL_DEPTH};
use crate::value::{
    Builtin, ClassValue, ClosureValue, InstanceValue, UpvalueRef, UpvalueState, Value,
};

/// Fast non-cryptographic hasher (FxHash) for internal VM symbol lookups.
#[derive(Default)]
struct FxHasher {
    hash: u64,
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut h = self.hash;
        for &b in bytes {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(K);
        }
        self.hash = h;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

struct CallFrame {
    closure: Rc<ClosureValue>,
    ip: usize,
    base: usize,
    drop_to: usize,
    return_override: Option<Value>,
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
    globals: FastMap<String, Value>,
    open_upvalues: Vec<UpvalueRef>,
    try_handlers: Vec<TryHandler>,
    output: W,
    input: Box<dyn BufRead>,
    interrupt_flag: Option<Arc<AtomicBool>>,
    max_steps: Option<u64>,
    steps: u64,
    limits_enabled: bool,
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
        let builtins = Builtin::all();
        let mut globals: FastMap<String, Value> =
            HashMap::with_capacity_and_hasher(builtins.len() + 32, Default::default());
        for &builtin in builtins {
            globals.insert(builtin.name().to_string(), Value::Builtin(builtin));
        }

        Self {
            stack: Vec::with_capacity(512),
            frames: Vec::with_capacity(64),
            globals,
            open_upvalues: Vec::new(),
            try_handlers: Vec::new(),
            output,
            input,
            interrupt_flag: None,
            max_steps: None,
            steps: 0,
            limits_enabled: false,
        }
    }

    /// Attaches a cooperative interruption flag (e.g. from Ctrl-C or a timeout watchdog).
    pub fn set_interrupt_flag(&mut self, flag: Option<Arc<AtomicBool>>) {
        self.interrupt_flag = flag;
        self.limits_enabled = self.interrupt_flag.is_some() || self.max_steps.is_some();
    }

    /// Caps the maximum number of VM bytecode instructions executed before returning a clean error.
    pub fn set_max_steps(&mut self, max_steps: Option<u64>) {
        self.max_steps = max_steps;
        self.steps = 0;
        self.limits_enabled = self.interrupt_flag.is_some() || self.max_steps.is_some();
    }

    #[inline(never)]
    fn check_execution_limits(&mut self, line: usize, column: usize) -> Result<(), RuntimeError> {
        if self
            .interrupt_flag
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(RuntimeError {
                message: "Execution interrupted.".to_string(),
                line,
                column,
            });
        }
        if let Some(limit) = self.max_steps {
            self.steps = self.steps.saturating_add(1);
            if self.steps > limit {
                return Err(RuntimeError {
                    message: format!("Execution step limit ({}) exceeded.", limit),
                    line,
                    column,
                });
            }
        }
        Ok(())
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
        self.steps = 0;

        let main_closure = Rc::new(ClosureValue {
            chunk: Rc::new(module.main.clone()),
            upvalues: Vec::new(),
        });
        self.frames.push(CallFrame {
            closure: main_closure,
            ip: 0,
            base: 0,
            drop_to: 0,
            return_override: None,
        });

        self.run_frames(0)
    }

    fn run_frames(&mut self, target_depth: usize) -> Result<Value, RuntimeError> {
        loop {
            match self.exec_until_trap(target_depth) {
                Ok(val) => return Ok(val),
                Err(err) => {
                    if !err.is_uncatchable() {
                        let matching_handler = self
                            .try_handlers
                            .last()
                            .copied()
                            .filter(|h| h.frame_index >= target_depth);
                        if let Some(handler) = matching_handler {
                            self.try_handlers.pop();
                            self.frames.truncate(handler.frame_index + 1);
                            self.close_upvalues_from(handler.stack_depth);
                            self.stack.truncate(handler.stack_depth);
                            self.stack.push(Value::String(err.message));
                            self.frames[handler.frame_index].ip = handler.catch_ip;
                            continue;
                        }
                    }
                    return Err(err);
                }
            }
        }
    }

    fn exec_until_trap(&mut self, target_depth: usize) -> Result<Value, RuntimeError> {
        let mut active = Some(self.frames.pop().expect("active frame missing"));
        let res = self.exec_loop(&mut active, target_depth);
        if let Some(frame) = active {
            self.frames.push(frame);
        }
        res
    }

    fn exec_loop(
        &mut self,
        active: &mut Option<CallFrame>,
        target_depth: usize,
    ) -> Result<Value, RuntimeError> {
        loop {
            let frame = active.as_mut().expect("active frame missing");
            let cur_ip = frame.ip;
            if self.limits_enabled {
                let (line, column) = span_at(&frame.closure, cur_ip);
                self.check_execution_limits(line, column)?;
            }
            let inst = frame.closure.chunk.instructions[cur_ip];
            frame.ip = cur_ip + 1;

            match inst {
                Instruction::LoadConst(idx) => {
                    let val = match &frame.closure.chunk.constants[idx as usize] {
                        Constant::Number(n) => Value::Number(*n),
                        Constant::String(s) => Value::String(s.clone()),
                        Constant::Bool(b) => Value::Bool(*b),
                        Constant::Null => Value::Null,
                        Constant::Function(chunk) => Value::new_closure(ClosureValue {
                            chunk: Rc::clone(chunk),
                            upvalues: Vec::new(),
                        }),
                    };
                    self.stack.push(val);
                }
                Instruction::LoadNull => self.stack.push(Value::Null),
                Instruction::LoadTrue => self.stack.push(Value::Bool(true)),
                Instruction::LoadFalse => self.stack.push(Value::Bool(false)),
                Instruction::Pop => {
                    if self.stack.pop().is_none() {
                        let (line, column) = span_at(&frame.closure, cur_ip);
                        return Err(underflow_err(line, column));
                    }
                }
                Instruction::PopN(n) => {
                    let new_len = self.stack.len().saturating_sub(n as usize);
                    self.stack.truncate(new_len);
                }
                Instruction::Dup => {
                    let top = match self.stack.last() {
                        Some(v) => v.clone(),
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    self.stack.push(top);
                }
                Instruction::Dup2 => {
                    let len = self.stack.len();
                    if len < 2 {
                        let (line, column) = span_at(&frame.closure, cur_ip);
                        return Err(underflow_err(line, column));
                    }
                    let a = self.stack[len - 2].clone();
                    let b = self.stack[len - 1].clone();
                    self.stack.push(a);
                    self.stack.push(b);
                }
                Instruction::LoadLocal(slot) => {
                    let val = self.stack[frame.base + slot as usize].clone();
                    self.stack.push(val);
                }
                Instruction::StoreLocal(slot) => {
                    let val = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    self.stack[frame.base + slot as usize] = val;
                }
                Instruction::LoadUpvalue(idx) => {
                    let uv = &frame.closure.upvalues[idx as usize];
                    let val = match &*uv.borrow() {
                        UpvalueState::Open(stack_idx) => self.stack[*stack_idx].clone(),
                        UpvalueState::Closed(v) => v.clone(),
                    };
                    self.stack.push(val);
                }
                Instruction::StoreUpvalue(idx) => {
                    let val = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    let uv = &frame.closure.upvalues[idx as usize];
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

                // --- Fast FxHashMap globals ---
                Instruction::DefineGlobal(idx) => {
                    let name = expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    let val = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    if let Some(slot) = self.globals.get_mut(name) {
                        *slot = val;
                    } else {
                        self.globals.insert(name.to_string(), val);
                    }
                }
                Instruction::LoadGlobal(idx) => {
                    let name = expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    if let Some(val) = self.globals.get(name) {
                        self.stack.push(val.clone());
                    } else {
                        let (line, column) = span_at(&frame.closure, cur_ip);
                        return Err(RuntimeError {
                            message: format!("Undefined variable '{}'.", name),
                            line,
                            column,
                        });
                    }
                }
                Instruction::StoreGlobal(idx) => {
                    let name = expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    let val = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    if let Some(slot) = self.globals.get_mut(name) {
                        *slot = val;
                    } else {
                        let (line, column) = span_at(&frame.closure, cur_ip);
                        return Err(RuntimeError {
                            message: format!("Undefined variable '{}'.", name),
                            line,
                            column,
                        });
                    }
                }

                // --- Hot-path inlined numeric arithmetic, in-place +=, & comparisons ---
                Instruction::AddLocal(slot) => {
                    let rhs = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    let target_idx = frame.base + slot as usize;
                    match (&mut self.stack[target_idx], rhs) {
                        (Value::Number(a), Value::Number(b)) => {
                            *a += b;
                        }
                        (Value::String(a), Value::String(b)) => {
                            a.push_str(&b);
                        }
                        (slot_ref, rhs_val) => {
                            let lhs_val = std::mem::replace(slot_ref, Value::Null);
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            let res = runtime::eval_binary(
                                BinaryOp::Add,
                                lhs_val,
                                rhs_val,
                                line,
                                column,
                            )?;
                            self.stack[target_idx] = res;
                        }
                    }
                }
                Instruction::AddLocalConst { slot, const_idx } => {
                    let target_idx = frame.base + slot as usize;
                    match (
                        &mut self.stack[target_idx],
                        &frame.closure.chunk.constants[const_idx as usize],
                    ) {
                        (Value::Number(a), Constant::Number(b)) => {
                            *a += *b;
                        }
                        (Value::String(a), Constant::String(b)) => {
                            a.push_str(b);
                        }
                        (slot_ref, constant) => {
                            let lhs_val = std::mem::replace(slot_ref, Value::Null);
                            let rhs_val = match constant {
                                Constant::Number(n) => Value::Number(*n),
                                Constant::String(s) => Value::String(s.clone()),
                                Constant::Bool(b) => Value::Bool(*b),
                                Constant::Null => Value::Null,
                                Constant::Function(c) => Value::new_closure(ClosureValue {
                                    chunk: Rc::clone(c),
                                    upvalues: Vec::new(),
                                }),
                            };
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            let res = runtime::eval_binary(
                                BinaryOp::Add,
                                lhs_val,
                                rhs_val,
                                line,
                                column,
                            )?;
                            self.stack[target_idx] = res;
                        }
                    }
                }
                Instruction::SubLocal(slot) => {
                    let rhs = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    let target_idx = frame.base + slot as usize;
                    match (&mut self.stack[target_idx], rhs) {
                        (Value::Number(a), Value::Number(b)) => {
                            *a -= b;
                        }
                        (slot_ref, rhs_val) => {
                            let lhs_val = std::mem::replace(slot_ref, Value::Null);
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            let res = runtime::eval_binary(
                                BinaryOp::Sub,
                                lhs_val,
                                rhs_val,
                                line,
                                column,
                            )?;
                            self.stack[target_idx] = res;
                        }
                    }
                }
                Instruction::LoadLocalSubConst { slot, const_idx } => {
                    let local_idx = frame.base + slot as usize;
                    match (
                        &self.stack[local_idx],
                        &frame.closure.chunk.constants[const_idx as usize],
                    ) {
                        (Value::Number(a), Constant::Number(b)) => {
                            self.stack.push(Value::Number(*a - *b));
                        }
                        (lhs_ref, constant) => {
                            let lhs_val = lhs_ref.clone();
                            let rhs_val = match constant {
                                Constant::Number(n) => Value::Number(*n),
                                Constant::String(s) => Value::String(s.clone()),
                                Constant::Bool(b) => Value::Bool(*b),
                                Constant::Null => Value::Null,
                                Constant::Function(c) => Value::new_closure(ClosureValue {
                                    chunk: Rc::clone(c),
                                    upvalues: Vec::new(),
                                }),
                            };
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            let res = runtime::eval_binary(
                                BinaryOp::Sub,
                                lhs_val,
                                rhs_val,
                                line,
                                column,
                            )?;
                            self.stack.push(res);
                        }
                    }
                }
                Instruction::Add => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let Value::Number(b) = self.stack[len - 1] {
                            if let Value::Number(a) = &mut self.stack[len - 2] {
                                *a += b;
                                self.stack.pop();
                                continue;
                            }
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Add, line, column)?;
                }
                Instruction::Sub => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let Value::Number(b) = self.stack[len - 1] {
                            if let Value::Number(a) = &mut self.stack[len - 2] {
                                *a -= b;
                                self.stack.pop();
                                continue;
                            }
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Sub, line, column)?;
                }
                Instruction::Mul => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let Value::Number(b) = self.stack[len - 1] {
                            if let Value::Number(a) = &mut self.stack[len - 2] {
                                *a *= b;
                                self.stack.pop();
                                continue;
                            }
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Mul, line, column)?;
                }
                Instruction::Div => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let Value::Number(b) = self.stack[len - 1] {
                            if b != 0.0 {
                                if let Value::Number(a) = &mut self.stack[len - 2] {
                                    *a /= b;
                                    self.stack.pop();
                                    continue;
                                }
                            }
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Div, line, column)?;
                }
                Instruction::Mod => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let Value::Number(b) = self.stack[len - 1] {
                            if b != 0.0 {
                                if let Value::Number(a) = &mut self.stack[len - 2] {
                                    *a %= b;
                                    self.stack.pop();
                                    continue;
                                }
                            }
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Mod, line, column)?;
                }
                Instruction::Equal => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a == *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::EqualEqual, line, column)?;
                }
                Instruction::NotEqual => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a != *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::BangEqual, line, column)?;
                }
                Instruction::Less => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a < *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Less, line, column)?;
                }
                Instruction::LessEqual => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a <= *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::LessEqual, line, column)?;
                }
                Instruction::Greater => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a > *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::Greater, line, column)?;
                }
                Instruction::GreaterEqual => {
                    let len = self.stack.len();
                    if len >= 2 {
                        if let (Value::Number(a), Value::Number(b)) =
                            (&self.stack[len - 2], &self.stack[len - 1])
                        {
                            let res = *a >= *b;
                            self.stack[len - 2] = Value::Bool(res);
                            self.stack.pop();
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::GreaterEqual, line, column)?;
                }
                Instruction::In => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.binary_op(BinaryOp::In, line, column)?;
                }
                Instruction::Negate => {
                    if let Some(Value::Number(n)) = self.stack.last_mut() {
                        *n = -*n;
                        continue;
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let val = self.pop(line, column)?;
                    let res = runtime::eval_unary(UnaryOp::Negate, val, line, column)?;
                    self.stack.push(res);
                }
                Instruction::Not => {
                    if let Some(top) = self.stack.last_mut() {
                        *top = Value::Bool(!top.is_truthy());
                        continue;
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    return Err(underflow_err(line, column));
                }

                // --- Containers, indexing & properties ---
                Instruction::BuildList(n) => {
                    let n = n as usize;
                    let start = self.stack.len() - n;
                    let items: Vec<Value> = self.stack.drain(start..).collect();
                    self.stack.push(Value::new_list(items));
                }
                Instruction::BuildDict(n) => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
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
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let index = self.pop(line, column)?;
                    let target = self.pop(line, column)?;
                    let val = runtime::get_index(target, index, line, column)?;
                    self.stack.push(val);
                }
                Instruction::SetIndex => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let value = self.pop(line, column)?;
                    let index = self.pop(line, column)?;
                    let target = self.pop(line, column)?;
                    runtime::set_index(target, index, value, line, column)?;
                }
                Instruction::GetProp(idx) => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let name = expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    let obj = self.pop(line, column)?;
                    let val = runtime::get_property(obj, name, line, column)?;
                    self.stack.push(val);
                }
                Instruction::SetProp(idx) => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let name = expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    let value = self.pop(line, column)?;
                    let obj = self.pop(line, column)?;
                    runtime::set_property(obj, name, value, line, column)?;
                }
                Instruction::BuildTuple(n) => {
                    let n = n as usize;
                    let start = self.stack.len() - n;
                    let items: Vec<Value> = self.stack.drain(start..).collect();
                    self.stack.push(Value::new_tuple(items));
                }
                Instruction::Unpack(n) => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let seq = self.pop(line, column)?;
                    let items = runtime::unpack_sequence(seq, n as usize, line, column)?;
                    self.stack.extend(items);
                }

                // --- Control flow & iteration ---
                Instruction::Jump(target) => {
                    frame.ip = target as usize;
                }
                Instruction::JumpIfFalse(target) => {
                    let cond = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    if !cond.is_truthy() {
                        frame.ip = target as usize;
                    }
                }
                Instruction::JumpIfFalsePeek(target) => {
                    let cond = match self.stack.last() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    if !cond.is_truthy() {
                        frame.ip = target as usize;
                    }
                }
                Instruction::JumpIfTruePeek(target) => {
                    let cond = match self.stack.last() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    if cond.is_truthy() {
                        frame.ip = target as usize;
                    }
                }
                Instruction::MakeIter => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let iterable = self.pop(line, column)?;
                    let items = runtime::make_iterable_items(iterable, line, column)?;
                    self.stack.push(Value::new_list(items));
                }
                Instruction::IterNext {
                    list_slot,
                    idx_slot,
                    exit_target,
                } => {
                    let idx_pos = frame.base + idx_slot as usize;
                    let idx = match &self.stack[idx_pos] {
                        Value::Number(n) => *n as usize,
                        _ => 0,
                    };
                    let next_item = match &self.stack[frame.base + list_slot as usize] {
                        Value::List(items) => items.borrow().get(idx).cloned(),
                        _ => None,
                    };
                    if let Some(item) = next_item {
                        if let Value::Number(n) = &mut self.stack[idx_pos] {
                            *n = (idx + 1) as f64;
                        } else {
                            self.stack[idx_pos] = Value::Number((idx + 1) as f64);
                        }
                        self.stack.push(item);
                    } else {
                        frame.ip = exit_target as usize;
                    }
                }

                // --- Closures, zero-clone-return calls & zero-alloc method invocation ---
                Instruction::Closure(idx) => {
                    let func_chunk = match &frame.closure.chunk.constants[idx as usize] {
                        Constant::Function(c) => Rc::clone(c),
                        _ => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(RuntimeError {
                                message:
                                    "Corrupt bytecode: expected Function constant for CLOSURE."
                                        .to_string(),
                                line,
                                column,
                            });
                        }
                    };
                    let mut captured = Vec::with_capacity(func_chunk.upvalues.len());
                    for uv in &func_chunk.upvalues {
                        if uv.is_local {
                            captured.push(self.capture_upvalue(frame.base + uv.index as usize));
                        } else {
                            captured.push(Rc::clone(&frame.closure.upvalues[uv.index as usize]));
                        }
                    }
                    self.stack.push(Value::new_closure(ClosureValue {
                        chunk: func_chunk,
                        upvalues: captured,
                    }));
                }
                Instruction::Call(argc) => {
                    let argc = argc as usize;
                    let callee_idx = self.stack.len() - argc - 1;
                    // Fast path: direct Likha Closure call (pure move of caller frame, 1 Rc::clone total).
                    if let Value::Closure(callee_closure) = &self.stack[callee_idx] {
                        if argc == callee_closure.chunk.arity as usize
                            && self.frames.len() < MAX_CALL_DEPTH
                        {
                            let old_frame = std::mem::replace(
                                frame,
                                CallFrame {
                                    closure: Rc::clone(callee_closure),
                                    ip: 0,
                                    base: callee_idx + 1,
                                    drop_to: callee_idx,
                                    return_override: None,
                                },
                            );
                            self.frames.push(old_frame);
                            continue;
                        }
                    }
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    self.frames.push(active.take().unwrap());
                    self.dispatch_call(argc, line, column)?;
                    *active = Some(self.frames.pop().expect("active frame missing"));
                }
                Instruction::InvokeMethod { name_idx, argc } => {
                    let argc = argc as usize;
                    let recv_idx = self.stack.len() - argc - 1;
                    let name = expect_const_name(&frame.closure.chunk.constants[name_idx as usize]);

                    let mut fast_method: Option<Rc<ClosureValue>> = None;
                    let mut field_override: Option<Value> = None;

                    if let Value::Instance(inst) = &self.stack[recv_idx] {
                        if let Some(fval) = inst.fields.borrow().get(name) {
                            field_override = Some(fval.clone());
                        } else if let Some(Value::Closure(m_closure)) = inst.class.find_method(name)
                        {
                            fast_method = Some(m_closure);
                        }
                    }

                    if let Some(method_closure) = fast_method {
                        let new_argc = argc + 1;
                        if new_argc != method_closure.chunk.arity as usize {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(RuntimeError {
                                message: format!(
                                    "Method '{}' expects {} argument(s), got {}.",
                                    name,
                                    method_closure.chunk.arity.saturating_sub(1),
                                    argc
                                ),
                                line,
                                column,
                            });
                        }
                        if self.frames.len() >= MAX_CALL_DEPTH {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(RuntimeError {
                                message: format!(
                                    "Maximum call depth ({}) exceeded while calling '{}'.",
                                    MAX_CALL_DEPTH, name
                                ),
                                line,
                                column,
                            });
                        }
                        let old_frame = std::mem::replace(
                            frame,
                            CallFrame {
                                closure: method_closure,
                                ip: 0,
                                base: recv_idx,
                                drop_to: recv_idx,
                                return_override: None,
                            },
                        );
                        self.frames.push(old_frame);
                        continue;
                    }

                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let callee_val = if let Some(fval) = field_override {
                        fval
                    } else {
                        let recv = self.stack[recv_idx].clone();
                        runtime::get_property(recv, name, line, column)?
                    };
                    self.stack[recv_idx] = callee_val;
                    self.frames.push(active.take().unwrap());
                    self.dispatch_call(argc, line, column)?;
                    *active = Some(self.frames.pop().expect("active frame missing"));
                }
                Instruction::BuildModule {
                    name_idx,
                    export_count,
                } => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let mod_name =
                        expect_const_name(&frame.closure.chunk.constants[name_idx as usize])
                            .to_string();
                    let count = export_count as usize;
                    let start = self.stack.len() - (count * 2);
                    let flat: Vec<Value> = self.stack.drain(start..).collect();
                    let mut exports = HashMap::with_capacity(count);
                    let mut iter = flat.into_iter();
                    while let (Some(k_val), Some(v_val)) = (iter.next(), iter.next()) {
                        let key = match k_val {
                            Value::String(s) => s,
                            _ => {
                                return Err(RuntimeError {
                                    message:
                                        "Corrupt bytecode: expected String module export name."
                                            .to_string(),
                                    line,
                                    column,
                                })
                            }
                        };
                        exports.insert(key, v_val);
                    }
                    self.stack.push(Value::new_module(mod_name, exports));
                }
                Instruction::BuildClass {
                    name_idx,
                    method_count,
                    has_super,
                } => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let class_name =
                        expect_const_name(&frame.closure.chunk.constants[name_idx as usize])
                            .to_string();
                    let count = method_count as usize;
                    let pair_start = self.stack.len() - (count * 2);
                    let flat: Vec<Value> = self.stack.drain(pair_start..).collect();
                    let mut methods = HashMap::with_capacity(count);
                    let mut iter = flat.into_iter();
                    while let (Some(name_val), Some(method_val)) = (iter.next(), iter.next()) {
                        let m_name = match name_val {
                            Value::String(s) => s,
                            _ => {
                                return Err(RuntimeError {
                                    message: "Corrupt bytecode: expected String method name."
                                        .to_string(),
                                    line,
                                    column,
                                })
                            }
                        };
                        methods.insert(m_name, method_val);
                    }

                    let superclass = if has_super {
                        let parent_val = self.pop(line, column)?;
                        match parent_val {
                            Value::Class(cls) => Some(cls),
                            other => {
                                return Err(RuntimeError {
                                    message: format!(
                                        "Superclass must be a Class, found {}.",
                                        other.type_name()
                                    ),
                                    line,
                                    column,
                                })
                            }
                        }
                    } else {
                        None
                    };

                    self.stack.push(Value::new_class(ClassValue {
                        name: class_name,
                        superclass,
                        methods,
                    }));
                }
                Instruction::GetSuper(idx) => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let method_name =
                        expect_const_name(&frame.closure.chunk.constants[idx as usize]);
                    let superclass = self.pop(line, column)?;
                    let receiver = self.pop(line, column)?;
                    let bound =
                        runtime::get_super_method(receiver, superclass, method_name, line, column)?;
                    self.stack.push(bound);
                }
                Instruction::Return => {
                    let ret_val = match self.stack.pop() {
                        Some(v) => v,
                        None => {
                            let (line, column) = span_at(&frame.closure, cur_ip);
                            return Err(underflow_err(line, column));
                        }
                    };
                    let finished_base = frame.base;
                    let finished_drop_to = frame.drop_to;
                    let finished_override = frame.return_override.take();
                    self.close_upvalues_from(finished_base);
                    let final_val = finished_override.unwrap_or(ret_val);
                    if self.frames.len() == target_depth {
                        if target_depth == 0 {
                            self.stack.clear();
                        } else {
                            self.stack.truncate(finished_drop_to);
                        }
                        active.take();
                        return Ok(final_val);
                    }
                    self.stack.truncate(finished_drop_to);
                    self.stack.push(final_val);
                    *frame = self.frames.pop().expect("caller frame missing");
                }
                Instruction::PushTry(target) => {
                    self.try_handlers.push(TryHandler {
                        frame_index: self.frames.len(),
                        catch_ip: target as usize,
                        stack_depth: self.stack.len(),
                    });
                }
                Instruction::PopTry => {
                    self.try_handlers.pop();
                }
                Instruction::Print => {
                    let (line, column) = span_at(&frame.closure, cur_ip);
                    let val = self.pop(line, column)?;
                    writeln!(self.output, "{}", val).map_err(|err| RuntimeError {
                        message: format!("Failed to write output: {}", err),
                        line,
                        column,
                    })?;
                }
            }
        }
    }

    fn dispatch_call(
        &mut self,
        argc: usize,
        line: usize,
        column: usize,
    ) -> Result<(), RuntimeError> {
        let callee_idx = self.stack.len() - argc - 1;
        let callee = self.stack[callee_idx].clone();
        match callee {
            Value::Builtin(Builtin::HttpServe) => {
                let args: Vec<Value> = self.stack.drain(callee_idx + 1..).collect();
                self.stack.pop(); // pop callee
                let (addr, handler, max_requests) =
                    runtime::parse_http_serve_args(&args, line, column)?;
                http::serve_http(
                    &addr,
                    max_requests,
                    |req_val| self.invoke_value_sync(handler.clone(), vec![req_val], line, column),
                    line,
                    column,
                )?;
                self.stack.push(Value::Null);
            }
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
                if self.frames.len() > MAX_CALL_DEPTH {
                    return Err(RuntimeError {
                        message: format!(
                            "Maximum call depth ({}) exceeded while calling '{}'.",
                            MAX_CALL_DEPTH, callee_closure.chunk.name
                        ),
                        line,
                        column,
                    });
                }
                self.frames.push(CallFrame {
                    closure: callee_closure,
                    ip: 0,
                    base: callee_idx + 1,
                    drop_to: callee_idx,
                    return_override: None,
                });
            }
            Value::BoundMethod(bm) => {
                let method_closure = match &bm.method {
                    Value::Closure(c) => Rc::clone(c),
                    other => {
                        return Err(RuntimeError {
                            message: format!(
                                "Cannot invoke bound method backed by {}.",
                                other.type_name()
                            ),
                            line,
                            column,
                        })
                    }
                };
                let new_argc = argc + 1;
                if new_argc != method_closure.chunk.arity as usize {
                    return Err(RuntimeError {
                        message: format!(
                            "Method '{}' expects {} argument(s), got {}.",
                            bm.name,
                            method_closure.chunk.arity.saturating_sub(1),
                            argc
                        ),
                        line,
                        column,
                    });
                }
                if self.frames.len() > MAX_CALL_DEPTH {
                    return Err(RuntimeError {
                        message: format!(
                            "Maximum call depth ({}) exceeded while calling '{}'.",
                            MAX_CALL_DEPTH, bm.name
                        ),
                        line,
                        column,
                    });
                }
                self.stack[callee_idx] = Value::Closure(Rc::clone(&method_closure));
                self.stack
                    .insert(callee_idx + 1, Value::Instance(Rc::clone(&bm.receiver)));
                self.frames.push(CallFrame {
                    closure: method_closure,
                    ip: 0,
                    base: callee_idx + 1,
                    drop_to: callee_idx,
                    return_override: None,
                });
            }
            Value::NativeBoundMethod(nbm) => {
                let mut full_args = Vec::with_capacity(argc + 1);
                full_args.push(nbm.receiver.clone());
                full_args.extend(self.stack.drain(callee_idx + 1..));
                self.stack.pop(); // pop callee
                if nbm.builtin == Builtin::HttpServerStart {
                    let (server, addr, max_requests) =
                        runtime::parse_http_server_start_args(&full_args, line, column)?;
                    http::serve_server(
                        &server,
                        &addr,
                        max_requests,
                        |handler, call_args| {
                            self.invoke_value_sync(handler, call_args, line, column)
                        },
                        line,
                        column,
                    )?;
                    self.stack.push(Value::Null);
                } else {
                    let res = runtime::call_builtin(
                        nbm.builtin,
                        full_args,
                        &mut *self.input,
                        &mut self.output,
                        line,
                        column,
                    )?;
                    self.stack.push(res);
                }
            }
            Value::Class(class) => {
                let inst = Rc::new(InstanceValue::new(Rc::clone(&class)));
                if let Some(init_val) = class.find_method("init") {
                    let init_closure = match init_val {
                        Value::Closure(c) => c,
                        other => {
                            return Err(RuntimeError {
                                message: format!(
                                    "Constructor 'init' on '{}' is not callable ({}).",
                                    class.name,
                                    other.type_name()
                                ),
                                line,
                                column,
                            })
                        }
                    };
                    let new_argc = argc + 1;
                    if new_argc != init_closure.chunk.arity as usize {
                        return Err(RuntimeError {
                            message: format!(
                                "Class '{}' constructor 'init' expects {} argument(s), got {}.",
                                class.name,
                                init_closure.chunk.arity.saturating_sub(1),
                                argc
                            ),
                            line,
                            column,
                        });
                    }
                    if self.frames.len() > MAX_CALL_DEPTH {
                        return Err(RuntimeError {
                            message: format!(
                                "Maximum call depth ({}) exceeded while calling '{}.init'.",
                                MAX_CALL_DEPTH, class.name
                            ),
                            line,
                            column,
                        });
                    }
                    self.stack[callee_idx] = Value::Closure(Rc::clone(&init_closure));
                    self.stack
                        .insert(callee_idx + 1, Value::Instance(Rc::clone(&inst)));
                    self.frames.push(CallFrame {
                        closure: init_closure,
                        ip: 0,
                        base: callee_idx + 1,
                        drop_to: callee_idx,
                        return_override: Some(Value::Instance(inst)),
                    });
                } else {
                    if argc != 0 {
                        return Err(RuntimeError {
                            message: format!(
                                "Class '{}' takes 0 arguments (no 'init' method), got {}.",
                                class.name, argc
                            ),
                            line,
                            column,
                        });
                    }
                    self.stack.truncate(callee_idx);
                    self.stack.push(Value::Instance(inst));
                }
            }
            other => {
                return Err(RuntimeError {
                    message: format!("Cannot call value of type {}.", other.type_name()),
                    line,
                    column,
                })
            }
        }
        Ok(())
    }

    fn invoke_value_sync(
        &mut self,
        callee: Value,
        args: Vec<Value>,
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let target_depth = self.frames.len();
        let saved_stack_len = self.stack.len();
        let saved_try_len = self.try_handlers.len();

        let argc = args.len();
        self.stack.push(callee);
        self.stack.extend(args);

        if let Err(err) = self.dispatch_call(argc, line, column) {
            self.frames.truncate(target_depth);
            self.try_handlers.truncate(saved_try_len);
            self.close_upvalues_from(saved_stack_len);
            self.stack.truncate(saved_stack_len);
            return Err(err);
        }

        if self.frames.len() == target_depth {
            return self.pop(line, column);
        }

        match self.run_frames(target_depth) {
            Ok(val) => Ok(val),
            Err(err) => {
                self.frames.truncate(target_depth);
                self.try_handlers.truncate(saved_try_len);
                self.close_upvalues_from(saved_stack_len);
                self.stack.truncate(saved_stack_len);
                Err(err)
            }
        }
    }

    #[inline(never)]
    fn binary_op(&mut self, op: BinaryOp, line: usize, column: usize) -> Result<(), RuntimeError> {
        let right = self.pop(line, column)?;
        let left = self.pop(line, column)?;
        let res = runtime::eval_binary(op, left, right, line, column)?;
        self.stack.push(res);
        Ok(())
    }

    fn pop(&mut self, line: usize, column: usize) -> Result<Value, RuntimeError> {
        self.stack.pop().ok_or_else(|| underflow_err(line, column))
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

    #[inline]
    fn close_upvalues_from(&mut self, min_slot: usize) {
        if self.open_upvalues.is_empty() {
            return;
        }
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

#[inline]
fn span_at(closure: &Rc<ClosureValue>, ip: usize) -> (usize, usize) {
    let span = closure.chunk.spans[ip];
    (span.line as usize, span.column as usize)
}

#[cold]
fn underflow_err(line: usize, column: usize) -> RuntimeError {
    RuntimeError {
        message: "VM stack underflow.".to_string(),
        line,
        column,
    }
}

#[inline]
fn expect_const_name(constant: &Constant) -> &str {
    match constant {
        Constant::String(s) => s.as_str(),
        _ => panic!("validated bytecode guarantees global name constant is a String"),
    }
}
