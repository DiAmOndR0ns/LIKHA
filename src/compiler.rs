use std::fmt;
use std::rc::Rc;

use crate::ast::{BinaryOp, Expr, ExprKind, Literal, LogicalOp, Program, Stmt, StmtKind, UnaryOp};
use crate::bytecode::{BytecodeModule, Constant, FunctionChunk, Instruction, Span, UpvalueDesc};

#[derive(Debug, Clone, Copy, Default)]
pub struct CompileOptions {
    pub optimize: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[line {}, column {}] Compile error: {}",
            self.line, self.column, self.message
        )
    }
}

#[derive(Debug, Clone)]
struct Local {
    name: String,
    depth: usize,
    is_captured: bool,
}

#[derive(Debug, Clone)]
struct LoopContext {
    continue_target: usize,
    continue_scope_depth: usize,
    break_scope_depth: usize,
    try_depth: usize,
    break_jumps: Vec<usize>,
}

struct FunctionCompiler {
    chunk: FunctionChunk,
    locals: Vec<Local>,
    scope_depth: usize,
    loops: Vec<LoopContext>,
    try_depth: usize,
    self_param: Option<String>,
}

impl FunctionCompiler {
    fn new(name: impl Into<String>, arity: u16, is_script: bool, self_param: Option<String>) -> Self {
        Self {
            chunk: FunctionChunk::new(name, arity),
            locals: Vec::new(),
            scope_depth: if is_script { 0 } else { 1 },
            loops: Vec::new(),
            try_depth: 0,
            self_param,
        }
    }
}

pub struct Compiler {
    options: CompileOptions,
    frames: Vec<FunctionCompiler>,
}

impl Compiler {
    pub fn new(options: CompileOptions) -> Self {
        Self {
            options,
            frames: vec![FunctionCompiler::new("<main>", 0, true, None)],
        }
    }

    pub fn compile(mut self, program: &Program) -> Result<BytecodeModule, CompileError> {
        for stmt in &program.statements {
            self.compile_stmt(stmt)?;
        }

        let end_span = program
            .statements
            .last()
            .map(|s| Span::new(s.line, s.column))
            .unwrap_or(Span::new(1, 1));
        self.emit(Instruction::LoadNull, end_span);
        self.emit(Instruction::Return, end_span);

        let mut main = self.frames.pop().expect("main frame missing").chunk;
        if self.options.optimize {
            optimize_chunk(&mut main);
        }
        let module = BytecodeModule::new(main, self.options.optimize);
        module.validate().map_err(|e| CompileError {
            message: e.to_string(),
            line: 1,
            column: 1,
        })?;
        Ok(module)
    }

    fn current(&self) -> &FunctionCompiler {
        self.frames.last().expect("no active compiler frame")
    }

    fn current_mut(&mut self) -> &mut FunctionCompiler {
        self.frames.last_mut().expect("no active compiler frame")
    }

    fn emit(&mut self, inst: Instruction, span: Span) -> usize {
        self.current_mut().chunk.emit(inst, span)
    }

    fn current_offset(&self) -> usize {
        self.current().chunk.instructions.len()
    }

    fn add_constant(&mut self, value: Constant) -> u16 {
        self.current_mut().chunk.add_constant(value)
    }

    fn add_name_constant(&mut self, name: &str) -> u16 {
        self.add_constant(Constant::String(name.to_string()))
    }

    fn begin_scope(&mut self) {
        self.current_mut().scope_depth += 1;
    }

    fn end_scope(&mut self, span: Span) {
        let depth = self.current().scope_depth;
        self.pop_locals_above(depth - 1, span);
        self.current_mut().scope_depth -= 1;
    }

    fn pop_locals_above(&mut self, target_depth: usize, span: Span) {
        let mut uncaptured_run = 0u16;
        while self
            .current()
            .locals
            .last()
            .map_or(false, |l| l.depth > target_depth)
        {
            let local = self.current_mut().locals.pop().unwrap();
            if local.is_captured {
                self.flush_pops(&mut uncaptured_run, span);
                self.emit(Instruction::CloseUpvalue, span);
            } else {
                uncaptured_run += 1;
            }
        }
        self.flush_pops(&mut uncaptured_run, span);
    }

    fn emit_unwind_locals_above(&mut self, target_depth: usize, span: Span) {
        // Non-destructively emit pops/closes for locals above target_depth (used by break/continue).
        let to_pop: Vec<bool> = self
            .current()
            .locals
            .iter()
            .rev()
            .take_while(|l| l.depth > target_depth)
            .map(|l| l.is_captured)
            .collect();

        let mut uncaptured_run = 0u16;
        for captured in to_pop {
            if captured {
                self.flush_pops(&mut uncaptured_run, span);
                self.emit(Instruction::CloseUpvalue, span);
            } else {
                uncaptured_run += 1;
            }
        }
        self.flush_pops(&mut uncaptured_run, span);
    }

    fn flush_pops(&mut self, run: &mut u16, span: Span) {
        if *run == 1 {
            self.emit(Instruction::Pop, span);
            *run = 0;
        } else if *run > 1 {
            self.emit(Instruction::PopN(*run), span);
            *run = 0;
        }
    }

    fn declare_local(&mut self, name: impl Into<String>) -> u16 {
        let frame = self.current_mut();
        let slot = frame.locals.len() as u16;
        let depth = frame.scope_depth;
        frame.locals.push(Local {
            name: name.into(),
            depth,
            is_captured: false,
        });
        let count = frame.locals.len() as u16;
        if count > frame.chunk.max_locals {
            frame.chunk.max_locals = count;
        }
        slot
    }

    fn resolve_local(&self, frame_idx: usize, name: &str) -> Option<u16> {
        let locals = &self.frames[frame_idx].locals;
        for (i, local) in locals.iter().enumerate().rev() {
            if local.name == name {
                return Some(i as u16);
            }
        }
        None
    }

    fn resolve_upvalue(&mut self, frame_idx: usize, name: &str) -> Option<u16> {
        if frame_idx == 0 {
            return None;
        }

        if let Some(local_slot) = self.resolve_local(frame_idx - 1, name) {
            self.frames[frame_idx - 1].locals[local_slot as usize].is_captured = true;
            return Some(self.add_upvalue(frame_idx, true, local_slot));
        }

        if let Some(parent_uv) = self.resolve_upvalue(frame_idx - 1, name) {
            return Some(self.add_upvalue(frame_idx, false, parent_uv));
        }

        None
    }

    fn add_upvalue(&mut self, frame_idx: usize, is_local: bool, index: u16) -> u16 {
        let desc = UpvalueDesc { is_local, index };
        let upvalues = &mut self.frames[frame_idx].chunk.upvalues;
        if let Some(pos) = upvalues.iter().position(|u| *u == desc) {
            return pos as u16;
        }
        let idx = upvalues.len() as u16;
        upvalues.push(desc);
        idx
    }

    fn emit_load_var(&mut self, name: &str, span: Span) {
        let frame_idx = self.frames.len() - 1;
        if let Some(slot) = self.resolve_local(frame_idx, name) {
            self.emit(Instruction::LoadLocal(slot), span);
        } else if let Some(uv) = self.resolve_upvalue(frame_idx, name) {
            self.emit(Instruction::LoadUpvalue(uv), span);
        } else {
            let idx = self.add_name_constant(name);
            self.emit(Instruction::LoadGlobal(idx), span);
        }
    }

    fn emit_store_var(&mut self, name: &str, span: Span) {
        let frame_idx = self.frames.len() - 1;
        if let Some(slot) = self.resolve_local(frame_idx, name) {
            self.emit(Instruction::StoreLocal(slot), span);
        } else if let Some(uv) = self.resolve_upvalue(frame_idx, name) {
            self.emit(Instruction::StoreUpvalue(uv), span);
        } else {
            let idx = self.add_name_constant(name);
            self.emit(Instruction::StoreGlobal(idx), span);
        }
    }

    fn patch_jump(&mut self, jump_offset: usize, target: usize) {
        let target_u32 = target as u32;
        let inst = &mut self.current_mut().chunk.instructions[jump_offset];
        match inst {
            Instruction::Jump(t)
            | Instruction::JumpIfFalse(t)
            | Instruction::JumpIfFalsePeek(t)
            | Instruction::JumpIfTruePeek(t)
            | Instruction::PushTry(t)
            | Instruction::IterNext { exit_target: t, .. } => *t = target_u32,
            other => panic!("attempted to patch non-jump instruction {:?}", other),
        }
    }

    fn compile_stmt(&mut self, stmt: &Stmt) -> Result<(), CompileError> {
        let span = Span::new(stmt.line, stmt.column);
        match &stmt.kind {
            StmtKind::Let { name, value } => {
                self.compile_expr(value)?;
                if self.current().scope_depth > 0 {
                    // The initialized value sits right on top of the stack as the new local slot.
                    self.declare_local(name.clone());
                } else {
                    let idx = self.add_name_constant(name);
                    self.emit(Instruction::DefineGlobal(idx), span);
                }
                Ok(())
            }
            StmtKind::LetDestructure { names, value } => {
                self.compile_expr(value)?;
                self.emit(Instruction::Unpack(names.len() as u16), span);
                if self.current().scope_depth > 0 {
                    // Unpack pushes elements in forward order (0..N), matching local slots directly.
                    for name in names {
                        self.declare_local(name.clone());
                    }
                } else {
                    // Top of stack is the last unpacked element, so define globals in reverse.
                    for name in names.iter().rev() {
                        let idx = self.add_name_constant(name);
                        self.emit(Instruction::DefineGlobal(idx), span);
                    }
                }
                Ok(())
            }
            StmtKind::Assign { name, value } => {
                self.compile_expr(value)?;
                self.emit_store_var(name, span);
                Ok(())
            }
            StmtKind::CompoundAssign { name, op, value } => {
                if matches!(op, BinaryOp::Add | BinaryOp::Sub) {
                    let frame_idx = self.frames.len() - 1;
                    if let Some(slot) = self.resolve_local(frame_idx, name) {
                        if !self.frames[frame_idx].locals[slot as usize].is_captured {
                            if *op == BinaryOp::Add {
                                let folded_lit = if self.options.optimize {
                                    fold_constant_expr(value)
                                } else if let ExprKind::Literal(lit) = &value.kind {
                                    Some(lit.clone())
                                } else {
                                    None
                                };
                                match folded_lit {
                                    Some(Literal::Number(n)) => {
                                        let const_idx = self.add_constant(Constant::Number(n));
                                        self.emit(
                                            Instruction::AddLocalConst { slot, const_idx },
                                            span,
                                        );
                                        return Ok(());
                                    }
                                    Some(Literal::String(s)) => {
                                        let const_idx = self.add_constant(Constant::String(s));
                                        self.emit(
                                            Instruction::AddLocalConst { slot, const_idx },
                                            span,
                                        );
                                        return Ok(());
                                    }
                                    _ => {}
                                }
                                self.compile_expr(value)?;
                                self.emit(Instruction::AddLocal(slot), span);
                                return Ok(());
                            } else {
                                self.compile_expr(value)?;
                                self.emit(Instruction::SubLocal(slot), span);
                                return Ok(());
                            }
                        }
                    }
                }
                self.emit_load_var(name, span);
                self.compile_expr(value)?;
                self.emit_binary_op(*op, span);
                self.emit_store_var(name, span);
                Ok(())
            }
            StmtKind::IndexAssign {
                target,
                index,
                value,
            } => {
                self.compile_expr(target)?;
                self.compile_expr(index)?;
                self.compile_expr(value)?;
                self.emit(Instruction::SetIndex, span);
                Ok(())
            }
            StmtKind::IndexCompoundAssign {
                target,
                index,
                op,
                value,
            } => {
                // Evaluate target & index once: [target, index] -> DUP2 -> [t, i, t, i]
                // -> GET_INDEX -> [t, i, current] -> rhs -> op -> [t, i, updated] -> SET_INDEX.
                self.compile_expr(target)?;
                self.compile_expr(index)?;
                self.emit(Instruction::Dup2, span);
                self.emit(Instruction::GetIndex, span);
                self.compile_expr(value)?;
                self.emit_binary_op(*op, span);
                self.emit(Instruction::SetIndex, span);
                Ok(())
            }
            StmtKind::PropAssign {
                object,
                name,
                value,
            } => {
                self.compile_expr(object)?;
                self.compile_expr(value)?;
                let name_idx = self.add_name_constant(name);
                self.emit(Instruction::SetProp(name_idx), span);
                Ok(())
            }
            StmtKind::PropCompoundAssign {
                object,
                name,
                op,
                value,
            } => {
                self.compile_expr(object)?;
                self.emit(Instruction::Dup, span);
                let name_idx = self.add_name_constant(name);
                self.emit(Instruction::GetProp(name_idx), span);
                self.compile_expr(value)?;
                self.emit_binary_op(*op, span);
                self.emit(Instruction::SetProp(name_idx), span);
                Ok(())
            }
            StmtKind::Print { value } => {
                self.compile_expr(value)?;
                self.emit(Instruction::Print, span);
                Ok(())
            }
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                if self.options.optimize {
                    if let Some(cond_lit) = fold_constant_expr(condition) {
                        if literal_is_truthy(&cond_lit) {
                            self.begin_scope();
                            self.compile_block_stmts(then_branch)?;
                            self.end_scope(span);
                        } else if let Some(else_stmts) = else_branch {
                            self.begin_scope();
                            self.compile_block_stmts(else_stmts)?;
                            self.end_scope(span);
                        }
                        return Ok(());
                    }
                }

                self.compile_expr(condition)?;
                let jump_to_else = self.emit(Instruction::JumpIfFalse(0), span);

                self.begin_scope();
                self.compile_block_stmts(then_branch)?;
                self.end_scope(span);

                if let Some(else_stmts) = else_branch {
                    let jump_to_end = self.emit(Instruction::Jump(0), span);
                    let else_start = self.current_offset();
                    self.patch_jump(jump_to_else, else_start);

                    self.begin_scope();
                    self.compile_block_stmts(else_stmts)?;
                    self.end_scope(span);

                    let end_offset = self.current_offset();
                    self.patch_jump(jump_to_end, end_offset);
                } else {
                    let end_offset = self.current_offset();
                    self.patch_jump(jump_to_else, end_offset);
                }
                Ok(())
            }
            StmtKind::While { condition, body } => {
                let const_cond = if self.options.optimize {
                    fold_constant_expr(condition)
                } else {
                    None
                };
                if let Some(ref lit) = const_cond {
                    if !literal_is_truthy(lit) {
                        return Ok(());
                    }
                }

                let loop_start = self.current_offset();
                let exit_jump = if const_cond.is_some() {
                    // Constant truthy loop (e.g. `while true:`): skip per-iteration condition check.
                    None
                } else {
                    self.compile_expr(condition)?;
                    Some(self.emit(Instruction::JumpIfFalse(0), span))
                };

                let outer_depth = self.current().scope_depth;
                let try_depth = self.current().try_depth;
                self.current_mut().loops.push(LoopContext {
                    continue_target: loop_start,
                    continue_scope_depth: outer_depth,
                    break_scope_depth: outer_depth,
                    try_depth,
                    break_jumps: Vec::new(),
                });

                self.begin_scope();
                self.compile_block_stmts(body)?;
                self.end_scope(span);

                self.emit(Instruction::Jump(loop_start as u32), span);
                let after_loop = self.current_offset();
                if let Some(ej) = exit_jump {
                    self.patch_jump(ej, after_loop);
                }

                let loop_ctx = self.current_mut().loops.pop().unwrap();
                for brk in loop_ctx.break_jumps {
                    self.patch_jump(brk, after_loop);
                }
                Ok(())
            }
            StmtKind::For {
                var,
                iterable,
                body,
            } => {
                self.begin_scope();
                let iter_container_depth = self.current().scope_depth;

                self.compile_expr(iterable)?;
                self.emit(Instruction::MakeIter, span);
                let list_slot = self.declare_local("$iter_list");

                let zero_const = self.add_constant(Constant::Number(0.0));
                self.emit(Instruction::LoadConst(zero_const), span);
                let idx_slot = self.declare_local("$iter_idx");

                let loop_start = self.current_offset();
                let iter_next_offset = self.emit(
                    Instruction::IterNext {
                        list_slot,
                        idx_slot,
                        exit_target: 0,
                    },
                    span,
                );

                let try_depth = self.current().try_depth;
                self.current_mut().loops.push(LoopContext {
                    continue_target: loop_start,
                    continue_scope_depth: iter_container_depth,
                    break_scope_depth: iter_container_depth,
                    try_depth,
                    break_jumps: Vec::new(),
                });

                // Each iteration gets its own inner scope holding `var` (pushed by IterNext).
                self.begin_scope();
                self.declare_local(var.clone());
                for s in body {
                    self.compile_stmt(s)?;
                }
                self.end_scope(span);

                self.emit(Instruction::Jump(loop_start as u32), span);
                let after_loop = self.current_offset();
                self.patch_jump(iter_next_offset, after_loop);

                let loop_ctx = self.current_mut().loops.pop().unwrap();
                for brk in loop_ctx.break_jumps {
                    self.patch_jump(brk, after_loop);
                }

                self.end_scope(span);
                Ok(())
            }
            StmtKind::ForDestructure {
                vars,
                iterable,
                body,
            } => {
                self.begin_scope();
                let iter_container_depth = self.current().scope_depth;

                self.compile_expr(iterable)?;
                self.emit(Instruction::MakeIter, span);
                let list_slot = self.declare_local("$iter_list");

                let zero_const = self.add_constant(Constant::Number(0.0));
                self.emit(Instruction::LoadConst(zero_const), span);
                let idx_slot = self.declare_local("$iter_idx");

                let loop_start = self.current_offset();
                let iter_next_offset = self.emit(
                    Instruction::IterNext {
                        list_slot,
                        idx_slot,
                        exit_target: 0,
                    },
                    span,
                );

                let try_depth = self.current().try_depth;
                self.current_mut().loops.push(LoopContext {
                    continue_target: loop_start,
                    continue_scope_depth: iter_container_depth,
                    break_scope_depth: iter_container_depth,
                    try_depth,
                    break_jumps: Vec::new(),
                });

                self.begin_scope();
                self.emit(Instruction::Unpack(vars.len() as u16), span);
                for var in vars {
                    self.declare_local(var.clone());
                }
                for s in body {
                    self.compile_stmt(s)?;
                }
                self.end_scope(span);

                self.emit(Instruction::Jump(loop_start as u32), span);
                let after_loop = self.current_offset();
                self.patch_jump(iter_next_offset, after_loop);

                let loop_ctx = self.current_mut().loops.pop().unwrap();
                for brk in loop_ctx.break_jumps {
                    self.patch_jump(brk, after_loop);
                }

                self.end_scope(span);
                Ok(())
            }
            StmtKind::FnDecl { name, params, body } => {
                if self.current().scope_depth > 0 {
                    // Reserve local slot before compiling body so self-recursion captures it.
                    self.emit(Instruction::LoadNull, span);
                    let slot = self.declare_local(name.clone());
                    let const_idx = self.compile_function_chunk(name, params, body, span, None)?;
                    self.emit(Instruction::Closure(const_idx), span);
                    self.emit(Instruction::StoreLocal(slot), span);
                } else {
                    let const_idx = self.compile_function_chunk(name, params, body, span, None)?;
                    self.emit(Instruction::Closure(const_idx), span);
                    let name_idx = self.add_name_constant(name);
                    self.emit(Instruction::DefineGlobal(name_idx), span);
                }
                Ok(())
            }
            StmtKind::ClassDecl {
                name,
                superclass,
                methods,
            } => {
                let is_local_class = self.current().scope_depth > 0;
                let cls_slot = if is_local_class {
                    self.emit(Instruction::LoadNull, span);
                    Some(self.declare_local(name.clone()))
                } else {
                    None
                };

                let has_super = superclass.is_some();
                if let Some(parent_name) = superclass {
                    self.begin_scope();
                    self.emit_load_var(parent_name, span);
                    let super_slot = self.declare_local("super");
                    self.emit(Instruction::LoadLocal(super_slot), span);
                }

                for method in methods {
                    let m_span = Span::new(method.line, method.column);
                    let m_name_idx = self.add_name_constant(&method.name);
                    self.emit(Instruction::LoadConst(m_name_idx), m_span);
                    let self_param = method.params.first().cloned();
                    let fn_const = self.compile_function_chunk(
                        &method.name,
                        &method.params,
                        &method.body,
                        m_span,
                        self_param,
                    )?;
                    self.emit(Instruction::Closure(fn_const), m_span);
                }

                let name_idx = self.add_name_constant(name);
                self.emit(
                    Instruction::BuildClass {
                        name_idx,
                        method_count: methods.len() as u16,
                        has_super,
                    },
                    span,
                );

                if let Some(slot) = cls_slot {
                    self.emit(Instruction::StoreLocal(slot), span);
                } else {
                    self.emit(Instruction::DefineGlobal(name_idx), span);
                }

                if has_super {
                    self.end_scope(span);
                }
                Ok(())
            }
            StmtKind::TryCatch {
                try_body,
                error_var,
                catch_body,
            } => {
                let push_try_offset = self.emit(Instruction::PushTry(0), span);
                self.current_mut().try_depth += 1;

                self.begin_scope();
                for s in try_body {
                    self.compile_stmt(s)?;
                }
                self.end_scope(span);

                self.current_mut().try_depth -= 1;
                self.emit(Instruction::PopTry, span);
                let jump_over_catch = self.emit(Instruction::Jump(0), span);

                // Catch handler entry: VM pushes the caught error string onto the stack.
                let catch_start = self.current_offset();
                self.patch_jump(push_try_offset, catch_start);

                self.begin_scope();
                if let Some(err_name) = error_var {
                    self.declare_local(err_name.clone());
                } else {
                    self.emit(Instruction::Pop, span);
                }
                for s in catch_body {
                    self.compile_stmt(s)?;
                }
                self.end_scope(span);

                let after_catch = self.current_offset();
                self.patch_jump(jump_over_catch, after_catch);
                Ok(())
            }
            StmtKind::Import { path, .. } => Err(CompileError {
                message: format!(
                    "Unresolved import '{}'. Load the file via likha::loader::load_file_with_imports before compiling.",
                    path
                ),
                line: stmt.line,
                column: stmt.column,
            }),
            StmtKind::Return { value } => {
                if self.frames.len() == 1 {
                    return Err(CompileError {
                        message: "'return' can only be used inside a function.".to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                }
                if let Some(expr) = value {
                    self.compile_expr(expr)?;
                } else {
                    self.emit(Instruction::LoadNull, span);
                }
                let active_trys = self.current().try_depth;
                for _ in 0..active_trys {
                    self.emit(Instruction::PopTry, span);
                }
                self.emit(Instruction::Return, span);
                Ok(())
            }
            StmtKind::Break => {
                let (target_depth, target_try_depth) = match self.current().loops.last() {
                    Some(ctx) => (ctx.break_scope_depth, ctx.try_depth),
                    None => {
                        return Err(CompileError {
                            message: "'break' can only be used inside a loop.".to_string(),
                            line: stmt.line,
                            column: stmt.column,
                        })
                    }
                };
                let trys_to_pop = self.current().try_depth.saturating_sub(target_try_depth);
                for _ in 0..trys_to_pop {
                    self.emit(Instruction::PopTry, span);
                }
                self.emit_unwind_locals_above(target_depth, span);
                let brk_jump = self.emit(Instruction::Jump(0), span);
                self.current_mut()
                    .loops
                    .last_mut()
                    .unwrap()
                    .break_jumps
                    .push(brk_jump);
                Ok(())
            }
            StmtKind::Continue => {
                let (target, target_depth, target_try_depth) = match self.current().loops.last() {
                    Some(ctx) => (ctx.continue_target, ctx.continue_scope_depth, ctx.try_depth),
                    None => {
                        return Err(CompileError {
                            message: "'continue' can only be used inside a loop.".to_string(),
                            line: stmt.line,
                            column: stmt.column,
                        })
                    }
                };
                let trys_to_pop = self.current().try_depth.saturating_sub(target_try_depth);
                for _ in 0..trys_to_pop {
                    self.emit(Instruction::PopTry, span);
                }
                self.emit_unwind_locals_above(target_depth, span);
                self.emit(Instruction::Jump(target as u32), span);
                Ok(())
            }
            StmtKind::Expr(expr) => {
                self.compile_expr(expr)?;
                self.emit(Instruction::Pop, span);
                Ok(())
            }
        }
    }

    fn compile_function_chunk(
        &mut self,
        name: &str,
        params: &[String],
        body: &[Stmt],
        span: Span,
        self_param: Option<String>,
    ) -> Result<u16, CompileError> {
        self.frames.push(FunctionCompiler::new(
            name,
            params.len() as u16,
            false,
            self_param,
        ));

        for param in params {
            self.declare_local(param.clone());
        }

        self.compile_block_stmts(body)?;

        self.emit(Instruction::LoadNull, span);
        self.emit(Instruction::Return, span);

        let compiled = self.frames.pop().expect("function frame missing").chunk;
        Ok(self.add_constant(Constant::Function(Rc::new(compiled))))
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<(), CompileError> {
        let span = Span::new(expr.line, expr.column);

        if self.options.optimize {
            if let Some(folded) = fold_constant_expr(expr) {
                self.emit_literal(&folded, span);
                return Ok(());
            }
        }

        match &expr.kind {
            ExprKind::Literal(lit) => {
                self.emit_literal(lit, span);
                Ok(())
            }
            ExprKind::Identifier(name) => {
                self.emit_load_var(name, span);
                Ok(())
            }
            ExprKind::List(elements) => {
                for elem in elements {
                    self.compile_expr(elem)?;
                }
                self.emit(Instruction::BuildList(elements.len() as u16), span);
                Ok(())
            }
            ExprKind::Tuple(elements) => {
                for elem in elements {
                    self.compile_expr(elem)?;
                }
                self.emit(Instruction::BuildTuple(elements.len() as u16), span);
                Ok(())
            }
            ExprKind::Dict(entries) => {
                for (key, value) in entries {
                    self.compile_expr(key)?;
                    self.compile_expr(value)?;
                }
                self.emit(Instruction::BuildDict(entries.len() as u16), span);
                Ok(())
            }
            ExprKind::Lambda { params, body } => {
                let ret_stmt = Stmt::new(
                    StmtKind::Return {
                        value: Some((**body).clone()),
                    },
                    body.line,
                    body.column,
                );
                let const_idx =
                    self.compile_function_chunk("<lambda>", params, &[ret_stmt], span, None)?;
                self.emit(Instruction::Closure(const_idx), span);
                Ok(())
            }
            ExprKind::Unary { op, right } => {
                self.compile_expr(right)?;
                match op {
                    UnaryOp::Negate => self.emit(Instruction::Negate, span),
                    UnaryOp::Not => self.emit(Instruction::Not, span),
                };
                Ok(())
            }
            ExprKind::Binary { left, op, right } => {
                if *op == BinaryOp::Sub {
                    if let ExprKind::Identifier(name) = &left.kind {
                        let rhs_num = if self.options.optimize {
                            match fold_constant_expr(right) {
                                Some(Literal::Number(n)) => Some(n),
                                _ => None,
                            }
                        } else if let ExprKind::Literal(Literal::Number(n)) = &right.kind {
                            Some(*n)
                        } else {
                            None
                        };
                        if let Some(n) = rhs_num {
                            let frame_idx = self.frames.len() - 1;
                            if let Some(slot) = self.resolve_local(frame_idx, name) {
                                let const_idx = self.add_constant(Constant::Number(n));
                                self.emit(
                                    Instruction::LoadLocalSubConst { slot, const_idx },
                                    span,
                                );
                                return Ok(());
                            }
                        }
                    }
                }
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit_binary_op(*op, span);
                Ok(())
            }
            ExprKind::Logical { left, op, right } => {
                if self.options.optimize {
                    if let Some(lhs) = fold_constant_expr(left) {
                        match op {
                            LogicalOp::And => {
                                if literal_is_truthy(&lhs) {
                                    return self.compile_expr(right);
                                } else {
                                    self.emit_literal(&lhs, span);
                                    return Ok(());
                                }
                            }
                            LogicalOp::Or => {
                                if literal_is_truthy(&lhs) {
                                    self.emit_literal(&lhs, span);
                                    return Ok(());
                                } else {
                                    return self.compile_expr(right);
                                }
                            }
                        }
                    }
                }
                self.compile_expr(left)?;
                let short_circuit = match op {
                    LogicalOp::And => self.emit(Instruction::JumpIfFalsePeek(0), span),
                    LogicalOp::Or => self.emit(Instruction::JumpIfTruePeek(0), span),
                };
                self.emit(Instruction::Pop, span);
                self.compile_expr(right)?;
                let end = self.current_offset();
                self.patch_jump(short_circuit, end);
                Ok(())
            }
            ExprKind::Index { target, index } => {
                self.compile_expr(target)?;
                self.compile_expr(index)?;
                self.emit(Instruction::GetIndex, span);
                Ok(())
            }
            ExprKind::GetProp { object, name } => {
                self.compile_expr(object)?;
                let name_idx = self.add_name_constant(name);
                self.emit(Instruction::GetProp(name_idx), span);
                Ok(())
            }
            ExprKind::SuperProp { method } => {
                let self_name = self
                    .frames
                    .iter()
                    .rev()
                    .find_map(|f| f.self_param.clone())
                    .ok_or_else(|| CompileError {
                        message: "Cannot use 'super' outside of a class method.".to_string(),
                        line: expr.line,
                        column: expr.column,
                    })?;
                self.emit_load_var(&self_name, span);
                self.emit_load_var("super", span);
                let method_idx = self.add_name_constant(method);
                self.emit(Instruction::GetSuper(method_idx), span);
                Ok(())
            }
            ExprKind::MakeModule { name, exports } => {
                for (export_name, val_expr) in exports {
                    let e_idx = self.add_name_constant(export_name);
                    self.emit(Instruction::LoadConst(e_idx), span);
                    self.compile_expr(val_expr)?;
                }
                let name_idx = self.add_name_constant(name);
                self.emit(
                    Instruction::BuildModule {
                        name_idx,
                        export_count: exports.len() as u16,
                    },
                    span,
                );
                Ok(())
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::GetProp { object, name } = &callee.kind {
                    self.compile_expr(object)?;
                    for arg in args {
                        self.compile_expr(arg)?;
                    }
                    let name_idx = self.add_name_constant(name);
                    self.emit(
                        Instruction::InvokeMethod {
                            name_idx,
                            argc: args.len() as u16,
                        },
                        span,
                    );
                    return Ok(());
                }
                self.compile_expr(callee)?;
                for arg in args {
                    self.compile_expr(arg)?;
                }
                self.emit(Instruction::Call(args.len() as u16), span);
                Ok(())
            }
        }
    }

    fn emit_literal(&mut self, lit: &Literal, span: Span) {
        match lit {
            Literal::Null => {
                self.emit(Instruction::LoadNull, span);
            }
            Literal::Bool(true) => {
                self.emit(Instruction::LoadTrue, span);
            }
            Literal::Bool(false) => {
                self.emit(Instruction::LoadFalse, span);
            }
            Literal::Number(n) => {
                let idx = self.add_constant(Constant::Number(*n));
                self.emit(Instruction::LoadConst(idx), span);
            }
            Literal::String(s) => {
                let idx = self.add_constant(Constant::String(s.clone()));
                self.emit(Instruction::LoadConst(idx), span);
            }
        }
    }

    fn emit_binary_op(&mut self, op: BinaryOp, span: Span) {
        let inst = match op {
            BinaryOp::Add => Instruction::Add,
            BinaryOp::Sub => Instruction::Sub,
            BinaryOp::Mul => Instruction::Mul,
            BinaryOp::Div => Instruction::Div,
            BinaryOp::Mod => Instruction::Mod,
            BinaryOp::EqualEqual => Instruction::Equal,
            BinaryOp::BangEqual => Instruction::NotEqual,
            BinaryOp::Less => Instruction::Less,
            BinaryOp::LessEqual => Instruction::LessEqual,
            BinaryOp::Greater => Instruction::Greater,
            BinaryOp::GreaterEqual => Instruction::GreaterEqual,
            BinaryOp::In => Instruction::In,
        };
        self.emit(inst, span);
    }

    fn compile_block_stmts(&mut self, stmts: &[Stmt]) -> Result<(), CompileError> {
        for s in stmts {
            self.compile_stmt(s)?;
            if self.options.optimize
                && matches!(
                    s.kind,
                    StmtKind::Return { .. } | StmtKind::Break | StmtKind::Continue
                )
            {
                break;
            }
        }
        Ok(())
    }
}

fn optimize_chunk(chunk: &mut FunctionChunk) {
    // Recursively optimize nested function chunks first.
    for constant in &mut chunk.constants {
        if let Constant::Function(child) = constant {
            optimize_chunk(Rc::make_mut(child));
        }
    }

    // Jump-threading pass: collapse jump-to-jump chains directly to the final target.
    let len = chunk.instructions.len();
    let resolve_jump = |instructions: &[Instruction], mut target: u32| -> u32 {
        for _ in 0..16 {
            let idx = target as usize;
            if idx >= len {
                break;
            }
            if let Instruction::Jump(next) = instructions[idx] {
                if next == target {
                    break;
                }
                target = next;
            } else {
                break;
            }
        }
        target
    };

    let snapshot = chunk.instructions.clone();
    for inst in &mut chunk.instructions {
        match inst {
            Instruction::Jump(t)
            | Instruction::JumpIfFalse(t)
            | Instruction::JumpIfFalsePeek(t)
            | Instruction::JumpIfTruePeek(t)
            | Instruction::PushTry(t) => {
                *t = resolve_jump(&snapshot, *t);
            }
            Instruction::IterNext { exit_target, .. } => {
                *exit_target = resolve_jump(&snapshot, *exit_target);
            }
            _ => {}
        }
    }
}

fn fold_constant_expr(expr: &Expr) -> Option<Literal> {
    match &expr.kind {
        ExprKind::Literal(lit) => Some(lit.clone()),
        ExprKind::Unary { op, right } => {
            let rhs = fold_constant_expr(right)?;
            match (op, rhs) {
                (UnaryOp::Negate, Literal::Number(n)) => Some(Literal::Number(-n)),
                (UnaryOp::Not, lit) => Some(Literal::Bool(!literal_is_truthy(&lit))),
                _ => None,
            }
        }
        ExprKind::Binary { left, op, right } => {
            let l = fold_constant_expr(left)?;
            let r = fold_constant_expr(right)?;
            match (op, l, r) {
                (BinaryOp::Add, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Number(a + b))
                }
                (BinaryOp::Add, Literal::String(a), Literal::String(b)) => {
                    Some(Literal::String(format!("{}{}", a, b)))
                }
                (BinaryOp::Sub, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Number(a - b))
                }
                (BinaryOp::Mul, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Number(a * b))
                }
                (BinaryOp::Div, Literal::Number(a), Literal::Number(b)) if b != 0.0 => {
                    Some(Literal::Number(a / b))
                }
                (BinaryOp::Mod, Literal::Number(a), Literal::Number(b)) if b != 0.0 => {
                    Some(Literal::Number(a % b))
                }
                (BinaryOp::EqualEqual, a, b) => Some(Literal::Bool(a == b)),
                (BinaryOp::BangEqual, a, b) => Some(Literal::Bool(a != b)),
                (BinaryOp::Less, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Bool(a < b))
                }
                (BinaryOp::LessEqual, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Bool(a <= b))
                }
                (BinaryOp::Greater, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Bool(a > b))
                }
                (BinaryOp::GreaterEqual, Literal::Number(a), Literal::Number(b)) => {
                    Some(Literal::Bool(a >= b))
                }
                (BinaryOp::In, Literal::String(needle), Literal::String(haystack)) => {
                    Some(Literal::Bool(haystack.contains(&needle)))
                }
                _ => None,
            }
        }
        ExprKind::Logical { left, op, right } => {
            let lhs = fold_constant_expr(left)?;
            match op {
                LogicalOp::And => {
                    if literal_is_truthy(&lhs) {
                        fold_constant_expr(right)
                    } else {
                        Some(lhs)
                    }
                }
                LogicalOp::Or => {
                    if literal_is_truthy(&lhs) {
                        Some(lhs)
                    } else {
                        fold_constant_expr(right)
                    }
                }
            }
        }
        _ => None,
    }
}

fn literal_is_truthy(lit: &Literal) -> bool {
    match lit {
        Literal::Bool(b) => *b,
        Literal::Null => false,
        Literal::Number(n) => *n != 0.0 && !n.is_nan(),
        Literal::String(s) => !s.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn compile_src(source: &str, optimize: bool) -> BytecodeModule {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        let program = Parser::new(tokens).parse().expect("parse failed");
        Compiler::new(CompileOptions { optimize })
            .compile(&program)
            .expect("compile failed")
    }

    #[test]
    fn compiles_expressions_and_folds_constants_in_release_mode() {
        let debug_mod = compile_src("print(1 + 2 * 3)\n", false);
        assert!(debug_mod.main.instructions.contains(&Instruction::Add));
        assert!(debug_mod.main.instructions.contains(&Instruction::Mul));

        let release_mod = compile_src("print(1 + 2 * 3)\n", true);
        assert!(!release_mod.main.instructions.contains(&Instruction::Add));
        assert!(!release_mod.main.instructions.contains(&Instruction::Mul));
        assert!(release_mod.main.constants.contains(&Constant::Number(7.0)));
    }

    #[test]
    fn compiles_closures_with_upvalue_capture_descriptors() {
        let src = "\
fn make_adder(base):
    fn add(x):
        return base + x
    return add
";
        let module = compile_src(src, false);
        let make_adder = module
            .main
            .constants
            .iter()
            .find_map(|c| match c {
                Constant::Function(f) if f.name == "make_adder" => Some(f),
                _ => None,
            })
            .expect("make_adder chunk missing");

        let add = make_adder
            .constants
            .iter()
            .find_map(|c| match c {
                Constant::Function(f) if f.name == "add" => Some(f),
                _ => None,
            })
            .expect("add chunk missing");

        assert_eq!(
            add.upvalues,
            vec![UpvalueDesc {
                is_local: true,
                index: 0
            }]
        );
        assert!(add.instructions.contains(&Instruction::LoadUpvalue(0)));
    }

    #[test]
    fn compiles_loops_try_catch_and_round_trips_lbc() {
        let src = "\
let total = 0
for i in range(5):
    if i == 2:
        continue
    if i == 4:
        break
    total += i
try:
    print(total)
catch err:
    print(err)
";
        let module = compile_src(src, false);
        let bytes = module.encode();
        let decoded = BytecodeModule::decode(&bytes).expect("lbc decode failed");
        assert_eq!(module, decoded);
        assert!(module.main.instructions.contains(&Instruction::MakeIter));
        assert!(module
            .main
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::IterNext { .. })));
        assert!(module
            .main
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::PushTry(_))));
    }

    #[test]
    fn eliminates_dead_branches_code_and_threads_jumps_in_release_mode() {
        let src = "\
if false:
    print(\"dead_if\")
while false:
    print(\"dead_while\")
fn pick(x):
    if x == 1:
        return 10
        print(\"dead_after_return\")
    elif x == 2:
        return 20
    else:
        return 30
print(true and 42)
print(false or 99)
print(pick(2))
";
        let release_mod = compile_src(src, true);
        // Dead string constants should never even enter the constant pool.
        assert!(!release_mod
            .main
            .constants
            .contains(&Constant::String("dead_if".into())));
        assert!(!release_mod
            .main
            .constants
            .contains(&Constant::String("dead_while".into())));

        let pick = release_mod
            .main
            .constants
            .iter()
            .find_map(|c| match c {
                Constant::Function(f) if f.name == "pick" => Some(f),
                _ => None,
            })
            .expect("pick chunk missing");
        assert!(!pick
            .constants
            .contains(&Constant::String("dead_after_return".into())));

        // Verify jump-threading: no Jump in `pick` should point directly to another Jump.
        for inst in &pick.instructions {
            if let Instruction::Jump(target)
            | Instruction::JumpIfFalse(target)
            | Instruction::JumpIfFalsePeek(target)
            | Instruction::JumpIfTruePeek(target) = *inst
            {
                assert!(
                    !matches!(pick.instructions[target as usize], Instruction::Jump(_)),
                    "unthreaded jump target {} in pick",
                    target
                );
            }
        }
    }
}
