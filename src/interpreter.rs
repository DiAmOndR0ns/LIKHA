use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::ast::{
    BinaryOp, Expr, ExprKind, Literal, LogicalOp, MethodDecl, Program, Stmt, StmtKind,
};
use crate::environment::{EnvRef, Environment};
use crate::http;
use crate::loader;
use crate::runtime::{self, MAX_CALL_DEPTH};
use crate::value::{Builtin, ClassValue, FunctionValue, InstanceValue, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl RuntimeError {
    /// Returns true for host-initiated termination errors (interruption or step-budget
    /// exhaustion) that user `try ... catch` blocks must not swallow.
    pub fn is_uncatchable(&self) -> bool {
        self.message == "Execution interrupted."
            || self.message.starts_with("Execution step limit (")
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[line {}, column {}] Runtime error: {}",
            self.line, self.column, self.message
        )
    }
}

enum Flow {
    None(Option<Value>),
    Return(Value, usize, usize),
    Break(usize, usize),
    Continue(usize, usize),
    DebugStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugAction {
    Continue,
    Stop,
}

#[derive(Debug, Clone)]
pub struct DebugFrame {
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub env: EnvRef,
}

pub type DebugHook = Box<dyn FnMut(&[DebugFrame]) -> DebugAction>;

pub struct Interpreter<W: Write = io::Stdout> {
    env: EnvRef,
    output: W,
    input: Box<dyn BufRead>,
    call_depth: usize,
    debug_hook: Option<DebugHook>,
    debug_frames: Vec<DebugFrame>,
    interrupt_flag: Option<Arc<AtomicBool>>,
    max_steps: Option<u64>,
    steps: u64,
}

impl Interpreter<io::Stdout> {
    pub fn new() -> Self {
        Self::with_writer(io::stdout())
    }
}

impl Default for Interpreter<io::Stdout> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Write> Interpreter<W> {
    pub fn with_writer(output: W) -> Self {
        Self::with_io(Box::new(BufReader::new(io::stdin())), output)
    }

    pub fn with_io(input: Box<dyn BufRead>, output: W) -> Self {
        let env = Environment::new_global();
        register_builtins(&env);
        Self {
            env,
            output,
            input,
            call_depth: 0,
            debug_hook: None,
            debug_frames: Vec::new(),
            interrupt_flag: None,
            max_steps: None,
            steps: 0,
        }
    }

    pub fn set_debug_hook(&mut self, hook: Option<DebugHook>) {
        self.debug_hook = hook;
        self.debug_frames.clear();
    }

    /// Attaches a cooperative interruption flag (e.g. from Ctrl-C or a timeout watchdog).
    pub fn set_interrupt_flag(&mut self, flag: Option<Arc<AtomicBool>>) {
        self.interrupt_flag = flag;
    }

    /// Caps the maximum number of statement steps executed before returning a clean error.
    pub fn set_max_steps(&mut self, max_steps: Option<u64>) {
        self.max_steps = max_steps;
        self.steps = 0;
    }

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

    /// Evaluates a single Likha expression string inside an existing scope (used by DAP watch/hover).
    pub fn eval_expr_in_env(expr_src: &str, env: &EnvRef) -> Result<Value, String> {
        let tokens = crate::lexer::Lexer::new(expr_src)
            .scan_tokens()
            .map_err(|errs| {
                errs.into_iter()
                    .map(|e| e.message)
                    .collect::<Vec<_>>()
                    .join("; ")
            })?;
        let program = crate::parser::Parser::new(tokens).parse().map_err(|errs| {
            errs.into_iter()
                .map(|e| e.message)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let Some(stmt) = program.statements.first() else {
            return Ok(Value::Null);
        };
        let mut scratch = Interpreter {
            env: Rc::clone(env),
            output: Vec::<u8>::new(),
            input: Box::new(io::Cursor::new(Vec::<u8>::new())),
            call_depth: 0,
            debug_hook: None,
            debug_frames: Vec::new(),
            interrupt_flag: None,
            max_steps: Some(10_000),
            steps: 0,
        };
        match scratch.eval_stmt_value(stmt) {
            Ok(Some(val)) => Ok(val),
            Ok(None) => Ok(Value::Null),
            Err(err) => Err(err.message),
        }
    }

    pub fn env(&self) -> EnvRef {
        Rc::clone(&self.env)
    }

    pub fn output_mut(&mut self) -> &mut W {
        &mut self.output
    }

    pub fn reset(&mut self) {
        self.env = Environment::new_global();
        register_builtins(&self.env);
        self.call_depth = 0;
        self.debug_frames.clear();
        self.steps = 0;
    }

    pub fn execute(&mut self, program: &Program) -> Result<(), RuntimeError> {
        for stmt in &program.statements {
            match self.eval_stmt_flow(stmt)? {
                Flow::None(_) => {}
                Flow::DebugStop => break,
                Flow::Return(_, line, column) => {
                    return Err(RuntimeError {
                        message: "'return' can only be used inside a function.".to_string(),
                        line,
                        column,
                    })
                }
                Flow::Break(line, column) => {
                    return Err(RuntimeError {
                        message: "'break' can only be used inside a loop.".to_string(),
                        line,
                        column,
                    })
                }
                Flow::Continue(line, column) => {
                    return Err(RuntimeError {
                        message: "'continue' can only be used inside a loop.".to_string(),
                        line,
                        column,
                    })
                }
            }
        }
        Ok(())
    }

    pub fn eval_stmt(&mut self, stmt: &Stmt) -> Result<(), RuntimeError> {
        self.eval_stmt_value(stmt).map(|_| ())
    }

    /// Evaluates a top-level statement and returns `Some(value)` when it is an expression statement.
    pub fn eval_stmt_value(&mut self, stmt: &Stmt) -> Result<Option<Value>, RuntimeError> {
        match self.eval_stmt_flow(stmt)? {
            Flow::None(val) => Ok(val),
            Flow::DebugStop => Ok(None),
            Flow::Return(_, line, column) => Err(RuntimeError {
                message: "'return' can only be used inside a function.".to_string(),
                line,
                column,
            }),
            Flow::Break(line, column) => Err(RuntimeError {
                message: "'break' can only be used inside a loop.".to_string(),
                line,
                column,
            }),
            Flow::Continue(line, column) => Err(RuntimeError {
                message: "'continue' can only be used inside a loop.".to_string(),
                line,
                column,
            }),
        }
    }

    fn eval_stmt_flow(&mut self, stmt: &Stmt) -> Result<Flow, RuntimeError> {
        if self.interrupt_flag.is_some() || self.max_steps.is_some() {
            self.check_execution_limits(stmt.line, stmt.column)?;
        }
        if self.debug_hook.is_some() && stmt.line > 0 {
            if self.debug_frames.is_empty() {
                self.debug_frames.push(DebugFrame {
                    name: "<main>".to_string(),
                    line: stmt.line,
                    column: stmt.column,
                    env: Rc::clone(&self.env),
                });
            } else if let Some(top) = self.debug_frames.last_mut() {
                top.line = stmt.line;
                top.column = stmt.column;
                top.env = Rc::clone(&self.env);
            }
            if let Some(mut hook) = self.debug_hook.take() {
                let action = hook(&self.debug_frames);
                self.debug_hook = Some(hook);
                if action == DebugAction::Stop {
                    return Ok(Flow::DebugStop);
                }
            }
        }
        match &stmt.kind {
            StmtKind::Let { name, value } => {
                let evaluated = self.eval_expr(value)?;
                self.env.borrow_mut().define(name.clone(), evaluated);
                Ok(Flow::None(None))
            }
            StmtKind::LetDestructure { names, value } => {
                let evaluated = self.eval_expr(value)?;
                let items =
                    runtime::unpack_sequence(evaluated, names.len(), stmt.line, stmt.column)?;
                let mut env_mut = self.env.borrow_mut();
                for (name, item) in names.iter().zip(items) {
                    env_mut.define(name.clone(), item);
                }
                Ok(Flow::None(None))
            }
            StmtKind::Assign { name, value } => {
                let evaluated = self.eval_expr(value)?;
                self.env
                    .borrow_mut()
                    .assign(name, evaluated)
                    .map_err(|err| RuntimeError {
                        message: err.to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    })?;
                Ok(Flow::None(None))
            }
            StmtKind::CompoundAssign { name, op, value } => {
                self.eval_compound_assign(name, *op, value, stmt.line, stmt.column)
            }
            StmtKind::IndexAssign {
                target,
                index,
                value,
            } => self.eval_index_assign(target, index, value),
            StmtKind::IndexCompoundAssign {
                target,
                index,
                op,
                value,
            } => self.eval_index_compound_assign(target, index, *op, value, stmt.line, stmt.column),
            StmtKind::PropAssign {
                object,
                name,
                value,
            } => self.eval_prop_assign(object, name, value, stmt.line, stmt.column),
            StmtKind::PropCompoundAssign {
                object,
                name,
                op,
                value,
            } => self.eval_prop_compound_assign(object, name, *op, value, stmt.line, stmt.column),
            StmtKind::Print { value } => {
                let evaluated = self.eval_expr(value)?;
                writeln!(self.output, "{}", evaluated).map_err(|err| RuntimeError {
                    message: format!("Failed to write output: {}", err),
                    line: stmt.line,
                    column: stmt.column,
                })?;
                Ok(Flow::None(None))
            }
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond_value = self.eval_expr(condition)?;
                if cond_value.is_truthy() {
                    let block_env = Environment::new_child(Rc::clone(&self.env));
                    self.execute_block(then_branch, block_env)
                } else if let Some(else_stmts) = else_branch {
                    let block_env = Environment::new_child(Rc::clone(&self.env));
                    self.execute_block(else_stmts, block_env)
                } else {
                    Ok(Flow::None(None))
                }
            }
            StmtKind::While { condition, body } => {
                while self.eval_expr(condition)?.is_truthy() {
                    let loop_env = Environment::new_child(Rc::clone(&self.env));
                    match self.execute_block(body, loop_env)? {
                        Flow::None(_) | Flow::Continue(_, _) => {}
                        Flow::Break(_, _) => break,
                        Flow::DebugStop => return Ok(Flow::DebugStop),
                        ret @ Flow::Return(_, _, _) => return Ok(ret),
                    }
                }
                Ok(Flow::None(None))
            }
            StmtKind::For {
                var,
                iterable,
                body,
            } => self.eval_for_stmt(var, iterable, body),
            StmtKind::ForDestructure {
                vars,
                iterable,
                body,
            } => self.eval_for_destructure_stmt(vars, iterable, body, stmt.line, stmt.column),
            StmtKind::FnDecl { name, params, body } => {
                let func = FunctionValue {
                    name: name.clone(),
                    params: params.clone(),
                    body: body.clone(),
                    closure: Rc::clone(&self.env),
                };
                self.env
                    .borrow_mut()
                    .define(name.clone(), Value::new_function(func));
                Ok(Flow::None(None))
            }
            StmtKind::ClassDecl {
                name,
                superclass,
                methods,
            } => self.eval_class_decl(name, superclass.as_deref(), methods, stmt.line, stmt.column),
            StmtKind::TryCatch {
                try_body,
                error_var,
                catch_body,
            } => self.eval_try_catch(try_body, error_var.as_deref(), catch_body),
            StmtKind::Import { .. } => {
                let resolved = loader::resolve_imports_in_dir(
                    Program {
                        statements: vec![stmt.clone()],
                    },
                    Path::new("."),
                )
                .map_err(|err| RuntimeError {
                    message: err.to_string(),
                    line: stmt.line,
                    column: stmt.column,
                })?;
                for imported_stmt in &resolved.statements {
                    match self.eval_stmt_flow(imported_stmt)? {
                        Flow::None(_) => {}
                        signal => return Ok(signal),
                    }
                }
                Ok(Flow::None(None))
            }
            StmtKind::Return { value } => {
                let val = match value {
                    Some(expr) => self.eval_expr(expr)?,
                    None => Value::Null,
                };
                Ok(Flow::Return(val, stmt.line, stmt.column))
            }
            StmtKind::Break => Ok(Flow::Break(stmt.line, stmt.column)),
            StmtKind::Continue => Ok(Flow::Continue(stmt.line, stmt.column)),
            StmtKind::Expr(expr) => Ok(Flow::None(Some(self.eval_expr(expr)?))),
        }
    }

    fn execute_block(
        &mut self,
        statements: &[Stmt],
        new_env: EnvRef,
    ) -> Result<Flow, RuntimeError> {
        let previous = std::mem::replace(&mut self.env, new_env);
        let mut flow = Ok(Flow::None(None));
        for stmt in statements {
            match self.eval_stmt_flow(stmt) {
                Ok(Flow::None(_)) => {}
                Ok(signal) => {
                    flow = Ok(signal);
                    break;
                }
                Err(err) => {
                    flow = Err(err);
                    break;
                }
            }
        }
        self.env = previous;
        flow
    }

    pub fn eval_expr(&mut self, expr: &Expr) -> Result<Value, RuntimeError> {
        match &expr.kind {
            ExprKind::Literal(lit) => Ok(match lit {
                Literal::Number(n) => Value::Number(*n),
                Literal::String(s) => Value::String(s.clone()),
                Literal::Bool(b) => Value::Bool(*b),
                Literal::Null => Value::Null,
            }),
            ExprKind::Identifier(name) => self.env.borrow().get(name).map_err(|err| RuntimeError {
                message: err.to_string(),
                line: expr.line,
                column: expr.column,
            }),
            ExprKind::List(elements) => {
                let mut values = Vec::with_capacity(elements.len());
                for elem in elements {
                    values.push(self.eval_expr(elem)?);
                }
                Ok(Value::new_list(values))
            }
            ExprKind::Tuple(elements) => {
                let mut values = Vec::with_capacity(elements.len());
                for elem in elements {
                    values.push(self.eval_expr(elem)?);
                }
                Ok(Value::new_tuple(values))
            }
            ExprKind::Dict(entries) => self.eval_dict_expr(entries),
            ExprKind::Lambda { params, body } => {
                let return_stmt = Stmt::new(
                    StmtKind::Return {
                        value: Some((**body).clone()),
                    },
                    body.line,
                    body.column,
                );
                Ok(Value::new_function(FunctionValue {
                    name: "<lambda>".to_string(),
                    params: params.clone(),
                    body: vec![return_stmt],
                    closure: Rc::clone(&self.env),
                }))
            }
            ExprKind::Unary { op, right } => {
                let val = self.eval_expr(right)?;
                runtime::eval_unary(*op, val, expr.line, expr.column)
            }
            ExprKind::Logical { left, op, right } => {
                let left_val = self.eval_expr(left)?;
                match op {
                    LogicalOp::And => {
                        if !left_val.is_truthy() {
                            Ok(left_val)
                        } else {
                            self.eval_expr(right)
                        }
                    }
                    LogicalOp::Or => {
                        if left_val.is_truthy() {
                            Ok(left_val)
                        } else {
                            self.eval_expr(right)
                        }
                    }
                }
            }
            ExprKind::Binary { left, op, right } => {
                let left_val = self.eval_expr(left)?;
                let right_val = self.eval_expr(right)?;
                runtime::eval_binary(*op, left_val, right_val, expr.line, expr.column)
            }
            ExprKind::Index { target, index } => {
                let target_val = self.eval_expr(target)?;
                let index_val = self.eval_expr(index)?;
                runtime::get_index(target_val, index_val, index.line, index.column)
            }
            ExprKind::GetProp { object, name } => {
                let obj_val = self.eval_expr(object)?;
                runtime::get_property(obj_val, name, expr.line, expr.column)
            }
            ExprKind::SuperProp { method } => {
                let super_val = self.env.borrow().get("super").map_err(|_| RuntimeError {
                    message: "Cannot use 'super' outside of a subclass method.".to_string(),
                    line: expr.line,
                    column: expr.column,
                })?;
                let self_val = self.env.borrow().get("$self").map_err(|_| RuntimeError {
                    message: "Cannot use 'super' without an instance receiver.".to_string(),
                    line: expr.line,
                    column: expr.column,
                })?;
                runtime::get_super_method(self_val, super_val, method, expr.line, expr.column)
            }
            ExprKind::MakeModule { name, exports } => {
                let mut map = HashMap::with_capacity(exports.len());
                for (export_name, val_expr) in exports {
                    let val = self.eval_expr(val_expr)?;
                    map.insert(export_name.clone(), val);
                }
                Ok(Value::new_module(name.clone(), map))
            }
            ExprKind::Call { callee, args } => {
                self.eval_call_expr(callee, args, expr.line, expr.column)
            }
        }
    }

    #[inline(never)]
    fn eval_compound_assign(
        &mut self,
        name: &str,
        op: BinaryOp,
        value: &Expr,
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let current = self.env.borrow().get(name).map_err(|err| RuntimeError {
            message: err.to_string(),
            line,
            column,
        })?;
        let rhs = self.eval_expr(value)?;
        let updated = runtime::eval_binary(op, current, rhs, line, column)?;
        self.env
            .borrow_mut()
            .assign(name, updated)
            .map_err(|err| RuntimeError {
                message: err.to_string(),
                line,
                column,
            })?;
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_index_assign(
        &mut self,
        target: &Expr,
        index: &Expr,
        value: &Expr,
    ) -> Result<Flow, RuntimeError> {
        let target_val = self.eval_expr(target)?;
        let index_val = self.eval_expr(index)?;
        let new_val = self.eval_expr(value)?;
        runtime::set_index(target_val, index_val, new_val, index.line, index.column)?;
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_index_compound_assign(
        &mut self,
        target: &Expr,
        index: &Expr,
        op: BinaryOp,
        value: &Expr,
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let target_val = self.eval_expr(target)?;
        let index_val = self.eval_expr(index)?;
        let current = runtime::get_index(
            target_val.clone(),
            index_val.clone(),
            index.line,
            index.column,
        )?;
        let rhs = self.eval_expr(value)?;
        let updated = runtime::eval_binary(op, current, rhs, line, column)?;
        runtime::set_index(target_val, index_val, updated, index.line, index.column)?;
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_for_stmt(
        &mut self,
        var: &str,
        iterable: &Expr,
        body: &[Stmt],
    ) -> Result<Flow, RuntimeError> {
        let iter_val = self.eval_expr(iterable)?;
        let elements = runtime::make_iterable_items(iter_val, iterable.line, iterable.column)?;

        for item in elements {
            let loop_env = Environment::new_child(Rc::clone(&self.env));
            loop_env.borrow_mut().define(var.to_string(), item);
            match self.execute_block(body, loop_env)? {
                Flow::None(_) | Flow::Continue(_, _) => {}
                Flow::Break(_, _) => break,
                Flow::DebugStop => return Ok(Flow::DebugStop),
                ret @ Flow::Return(_, _, _) => return Ok(ret),
            }
        }
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_for_destructure_stmt(
        &mut self,
        vars: &[String],
        iterable: &Expr,
        body: &[Stmt],
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let iter_val = self.eval_expr(iterable)?;
        let elements = runtime::make_iterable_items(iter_val, iterable.line, iterable.column)?;

        for item in elements {
            let unpacked = runtime::unpack_sequence(item, vars.len(), line, column)?;
            let loop_env = Environment::new_child(Rc::clone(&self.env));
            {
                let mut env_mut = loop_env.borrow_mut();
                for (var, val) in vars.iter().zip(unpacked) {
                    env_mut.define(var.clone(), val);
                }
            }
            match self.execute_block(body, loop_env)? {
                Flow::None(_) | Flow::Continue(_, _) => {}
                Flow::Break(_, _) => break,
                Flow::DebugStop => return Ok(Flow::DebugStop),
                ret @ Flow::Return(_, _, _) => return Ok(ret),
            }
        }
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_try_catch(
        &mut self,
        try_body: &[Stmt],
        error_var: Option<&str>,
        catch_body: &[Stmt],
    ) -> Result<Flow, RuntimeError> {
        let try_env = Environment::new_child(Rc::clone(&self.env));
        match self.execute_block(try_body, try_env) {
            Ok(flow) => Ok(flow),
            Err(err) if err.is_uncatchable() => Err(err),
            Err(err) => {
                let catch_env = Environment::new_child(Rc::clone(&self.env));
                if let Some(var_name) = error_var {
                    catch_env
                        .borrow_mut()
                        .define(var_name.to_string(), Value::String(err.message));
                }
                self.execute_block(catch_body, catch_env)
            }
        }
    }

    #[inline(never)]
    fn eval_dict_expr(&mut self, entries: &[(Expr, Expr)]) -> Result<Value, RuntimeError> {
        let mut map: Vec<(String, Value)> = Vec::with_capacity(entries.len());
        for (key_expr, val_expr) in entries {
            let key_val = self.eval_expr(key_expr)?;
            let key = match key_val {
                Value::String(k) => k,
                other => {
                    return Err(RuntimeError {
                        message: format!(
                            "Dictionary keys must be Strings, found {}.",
                            other.type_name()
                        ),
                        line: key_expr.line,
                        column: key_expr.column,
                    })
                }
            };
            let val = self.eval_expr(val_expr)?;
            if let Some((_, existing)) = map.iter_mut().find(|(k, _)| k == &key) {
                *existing = val;
            } else {
                map.push((key, val));
            }
        }
        Ok(Value::new_dict(map))
    }

    #[inline(never)]
    fn eval_prop_assign(
        &mut self,
        object: &Expr,
        name: &str,
        value: &Expr,
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let obj_val = self.eval_expr(object)?;
        let new_val = self.eval_expr(value)?;
        runtime::set_property(obj_val, name, new_val, line, column)?;
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_prop_compound_assign(
        &mut self,
        object: &Expr,
        name: &str,
        op: BinaryOp,
        value: &Expr,
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let obj_val = self.eval_expr(object)?;
        let current = runtime::get_property(obj_val.clone(), name, line, column)?;
        let rhs = self.eval_expr(value)?;
        let updated = runtime::eval_binary(op, current, rhs, line, column)?;
        runtime::set_property(obj_val, name, updated, line, column)?;
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_class_decl(
        &mut self,
        name: &str,
        superclass: Option<&str>,
        methods: &[MethodDecl],
        line: usize,
        column: usize,
    ) -> Result<Flow, RuntimeError> {
        let parent_cls = if let Some(parent_name) = superclass {
            let parent_val = self
                .env
                .borrow()
                .get(parent_name)
                .map_err(|err| RuntimeError {
                    message: err.to_string(),
                    line,
                    column,
                })?;
            match parent_val {
                Value::Class(cls) => Some(cls),
                other => {
                    return Err(RuntimeError {
                        message: format!(
                            "Superclass '{}' must be a Class, found {}.",
                            parent_name,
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

        let method_env = if let Some(parent) = &parent_cls {
            let child = Environment::new_child(Rc::clone(&self.env));
            child
                .borrow_mut()
                .define("super", Value::Class(Rc::clone(parent)));
            child
        } else {
            Rc::clone(&self.env)
        };

        let mut methods_map = HashMap::with_capacity(methods.len());
        for method in methods {
            let func = FunctionValue {
                name: method.name.clone(),
                params: method.params.clone(),
                body: method.body.clone(),
                closure: Rc::clone(&method_env),
            };
            methods_map.insert(method.name.clone(), Value::new_function(func));
        }

        let class_val = Value::new_class(ClassValue {
            name: name.to_string(),
            superclass: parent_cls,
            methods: methods_map,
        });
        self.env.borrow_mut().define(name.to_string(), class_val);
        Ok(Flow::None(None))
    }

    #[inline(never)]
    fn eval_call_expr(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        let callee_val = self.eval_expr(callee)?;
        let mut arg_values = Vec::with_capacity(args.len());
        for arg in args {
            arg_values.push(self.eval_expr(arg)?);
        }
        self.invoke_value(callee_val, arg_values, line, column)
    }

    fn invoke_value(
        &mut self,
        callee_val: Value,
        arg_values: Vec<Value>,
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        match callee_val {
            Value::Builtin(Builtin::HttpServe) => {
                let (addr, handler, max_requests) =
                    runtime::parse_http_serve_args(&arg_values, line, column)?;
                http::serve_http(
                    &addr,
                    max_requests,
                    |req_val| self.invoke_value(handler.clone(), vec![req_val], line, column),
                    line,
                    column,
                )?;
                Ok(Value::Null)
            }
            Value::Builtin(builtin) => runtime::call_builtin(
                builtin,
                arg_values,
                &mut *self.input,
                &mut self.output,
                line,
                column,
            ),
            Value::Function(func) => {
                self.call_function_value(&func, arg_values, None, None, line, column)
            }
            Value::BoundMethod(bm) => {
                let mut full_args = Vec::with_capacity(arg_values.len() + 1);
                full_args.push(Value::Instance(Rc::clone(&bm.receiver)));
                full_args.extend(arg_values);
                match &bm.method {
                    Value::Function(func) => self.call_function_value(
                        func,
                        full_args,
                        Some(Rc::clone(&bm.receiver)),
                        None,
                        line,
                        column,
                    ),
                    other => Err(RuntimeError {
                        message: format!(
                            "Cannot invoke bound method backed by {}.",
                            other.type_name()
                        ),
                        line,
                        column,
                    }),
                }
            }
            Value::NativeBoundMethod(nbm) => {
                let mut full_args = Vec::with_capacity(arg_values.len() + 1);
                full_args.push(nbm.receiver.clone());
                full_args.extend(arg_values);
                if nbm.builtin == Builtin::HttpServerStart {
                    let (server, addr, max_requests) =
                        runtime::parse_http_server_start_args(&full_args, line, column)?;
                    http::serve_server(
                        &server,
                        &addr,
                        max_requests,
                        |handler, call_args| self.invoke_value(handler, call_args, line, column),
                        line,
                        column,
                    )?;
                    return Ok(Value::Null);
                }
                runtime::call_builtin(
                    nbm.builtin,
                    full_args,
                    &mut *self.input,
                    &mut self.output,
                    line,
                    column,
                )
            }
            Value::Class(class) => {
                let inst = Rc::new(InstanceValue::new(Rc::clone(&class)));
                if let Some(init_method) = class.find_method("init") {
                    let mut full_args = Vec::with_capacity(arg_values.len() + 1);
                    full_args.push(Value::Instance(Rc::clone(&inst)));
                    full_args.extend(arg_values);
                    match init_method {
                        Value::Function(func) => {
                            let _ = self.call_function_value(
                                &func,
                                full_args,
                                Some(Rc::clone(&inst)),
                                Some(&class.name),
                                line,
                                column,
                            )?;
                        }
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
                    }
                } else if !arg_values.is_empty() {
                    return Err(RuntimeError {
                        message: format!(
                            "Class '{}' takes 0 arguments (no 'init' method), got {}.",
                            class.name,
                            arg_values.len()
                        ),
                        line,
                        column,
                    });
                }
                Ok(Value::Instance(inst))
            }
            other => Err(RuntimeError {
                message: format!("Cannot call value of type {}.", other.type_name()),
                line,
                column,
            }),
        }
    }

    fn call_function_value(
        &mut self,
        func: &Rc<FunctionValue>,
        arg_values: Vec<Value>,
        receiver: Option<Rc<InstanceValue>>,
        ctor_class_name: Option<&str>,
        line: usize,
        column: usize,
    ) -> Result<Value, RuntimeError> {
        if arg_values.len() != func.params.len() {
            let message = if let Some(cls_name) = ctor_class_name {
                format!(
                    "Class '{}' constructor 'init' expects {} argument(s), got {}.",
                    cls_name,
                    func.params.len().saturating_sub(1),
                    arg_values.len().saturating_sub(1)
                )
            } else if receiver.is_some() {
                format!(
                    "Method '{}' expects {} argument(s), got {}.",
                    func.name,
                    func.params.len().saturating_sub(1),
                    arg_values.len().saturating_sub(1)
                )
            } else {
                format!(
                    "Function '{}' expects {} argument(s), got {}.",
                    func.name,
                    func.params.len(),
                    arg_values.len()
                )
            };
            return Err(RuntimeError {
                message,
                line,
                column,
            });
        }

        if self.call_depth >= MAX_CALL_DEPTH {
            let target = match ctor_class_name {
                Some(cls_name) => format!("{}.init", cls_name),
                None => func.name.clone(),
            };
            return Err(RuntimeError {
                message: format!(
                    "Maximum call depth ({}) exceeded while calling '{}'.",
                    MAX_CALL_DEPTH, target
                ),
                line,
                column,
            });
        }

        let call_env = Environment::new_child(Rc::clone(&func.closure));
        {
            let mut env_mut = call_env.borrow_mut();
            if let Some(inst) = receiver {
                env_mut.define("$self", Value::Instance(inst));
            }
            for (param, value) in func.params.iter().zip(arg_values) {
                env_mut.define(param.clone(), value);
            }
        }

        self.call_depth += 1;
        let pushed_debug_frame = if self.debug_hook.is_some() {
            if self.debug_frames.is_empty() {
                self.debug_frames.push(DebugFrame {
                    name: "<main>".to_string(),
                    line,
                    column,
                    env: Rc::clone(&self.env),
                });
            }
            self.debug_frames.push(DebugFrame {
                name: func.name.clone(),
                line,
                column,
                env: Rc::clone(&call_env),
            });
            true
        } else {
            false
        };
        let flow = self.execute_block(&func.body, call_env);
        if pushed_debug_frame {
            self.debug_frames.pop();
        }
        self.call_depth -= 1;

        match flow? {
            Flow::Return(val, _, _) => Ok(val),
            Flow::None(_) | Flow::DebugStop => Ok(Value::Null),
            Flow::Break(line, column) => Err(RuntimeError {
                message: "'break' can only be used inside a loop.".to_string(),
                line,
                column,
            }),
            Flow::Continue(line, column) => Err(RuntimeError {
                message: "'continue' can only be used inside a loop.".to_string(),
                line,
                column,
            }),
        }
    }
}

fn register_builtins(env: &EnvRef) {
    let mut env_mut = env.borrow_mut();
    for &builtin in Builtin::all() {
        env_mut.define(builtin.name(), Value::Builtin(builtin));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn run_output(source: &str) -> Result<String, RuntimeError> {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        let program = Parser::new(tokens).parse().expect("parse failed");
        let mut buf = Vec::new();
        {
            let mut interp = Interpreter::with_writer(&mut buf);
            interp.execute(&program)?;
        }
        Ok(String::from_utf8(buf).expect("valid utf-8 output"))
    }

    #[test]
    fn evaluates_expressions_and_print() {
        let src = "\
print(1 + 2 * 3)
print((1 + 2) * 3)
print(10 - 3 - 2)
print(9 / 2)
print(10 % 3)
print(-5)
print(!false)
print(!0)
print(\"Hello, \" + \"World!\")
print(3 == 3)
print(3 != 4)
print(\"a\" < \"b\")
print(null)
";
        assert_eq!(
            run_output(src).unwrap(),
            "7\n9\n5\n4.5\n1\n-5\ntrue\ntrue\nHello, World!\ntrue\ntrue\ntrue\nnull\n"
        );
    }

    #[test]
    fn handles_if_else_while_and_block_scoping() {
        let src = "\
let x = \"outer\"
if true:
    let x = \"inner\"
    print(x)
else:
    print(\"wrong\")
print(x)

let i = 0
while i < 3:
    let doubled = i * 2
    print(doubled)
    i = i + 1
print(i)
";
        assert_eq!(run_output(src).unwrap(), "inner\nouter\n0\n2\n4\n3\n");
    }

    #[test]
    fn handles_functions_lexical_closures_and_recursion() {
        let src = "\
let prefix = \"Hi\"
fn say(who):
    print(prefix + \", \" + who)

fn test_lexical():
    let prefix = \"Shadowed\"
    say(\"Romar\")

test_lexical()

fn countdown(n):
    if n > 0:
        print(n)
        countdown(n - 1)

countdown(3)
";
        assert_eq!(run_output(src).unwrap(), "Hi, Romar\n3\n2\n1\n");
    }

    #[test]
    fn evaluates_return_elif_logical_and_loop_controls() {
        let src = "\
fn grade(score):
    if score >= 90:
        return \"A\"
    elif score >= 80:
        return \"B\"
    elif score >= 70:
        return \"C\"
    else:
        return \"F\"

print(grade(95))
print(grade(84))
print(grade(72))
print(grade(50))

fn fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(7))

print(false and (1 / 0))
print(true or (1 / 0))
print(0 or \"fallback\")
print(\"ok\" and 42)

let out = []
for i in range(6):
    if i == 2:
        continue
    if i == 5:
        break
    push(out, i)
print(out)
";
        assert_eq!(
            run_output(src).unwrap(),
            "A\nB\nC\nF\n13\nfalse\ntrue\nfallback\n42\n[0, 1, 3, 4]\n"
        );
    }

    #[test]
    fn evaluates_lists_indexing_builtins_and_input() {
        let src = "\
let nums = [10, 20, 30]
print(len(nums))
print(nums[0])
print(nums[-1])
nums[1] = 25
push(nums, 40)
print(nums)
print(pop(nums))
print(nums + [50])
print(\"Romar\"[0] + \"Romar\"[-1])
print(str(22) + \" \" + type_of(nums) + \" \" + str(num(\"3.5\") + 1.5))
let user = input(\"Name? \")
print(\"Hi \" + user)
";
        let tokens = Lexer::new(src).scan_tokens().unwrap();
        let program = Parser::new(tokens).parse().unwrap();
        let mut out = Vec::new();
        {
            let mock_in = Box::new(io::Cursor::new("Romar\n"));
            let mut interp = Interpreter::with_io(mock_in, &mut out);
            interp.execute(&program).unwrap();
        }
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "3\n10\n30\n[10, 25, 30, 40]\n40\n[10, 25, 30, 50]\nRr\n22 List 5\nName? Hi Romar\n"
        );
    }

    #[test]
    fn reports_runtime_errors_with_locations() {
        let div_zero = run_output("print(10 / 0)\n").unwrap_err();
        assert_eq!(div_zero.line, 1);
        assert!(div_zero.message.contains("Division by zero"));

        let mod_zero = run_output("print(10 % 0)\n").unwrap_err();
        assert!(mod_zero.message.contains("Modulo by zero"));

        let bad_add = run_output("print(\"a\" + 1)\n").unwrap_err();
        assert!(bad_add.message.contains("Cannot add String and Number"));

        let bad_neg = run_output("print(-\"hi\")\n").unwrap_err();
        assert!(bad_neg.message.contains("Unary '-' requires a Number"));

        let bad_cmp = run_output("print(1 < \"2\")\n").unwrap_err();
        assert!(bad_cmp.message.contains("Cannot compare Number and String"));

        let undef_read = run_output("print(nope)\n").unwrap_err();
        assert!(undef_read.message.contains("Undefined variable 'nope'"));

        let undef_assign = run_output("nope = 1\n").unwrap_err();
        assert!(undef_assign.message.contains("Undefined variable 'nope'"));

        let not_callable = run_output("let x = 5\nx()\n").unwrap_err();
        assert_eq!(not_callable.line, 2);
        assert!(not_callable
            .message
            .contains("Cannot call value of type Number"));

        let wrong_arity = run_output("fn f(a, b):\n    print(a)\nf(1)\n").unwrap_err();
        assert_eq!(wrong_arity.line, 3);
        assert!(wrong_arity.message.contains("expects 2 argument(s), got 1"));

        let stack_limit = run_output("fn boom():\n    boom()\nboom()\n").unwrap_err();
        assert!(stack_limit.message.contains("Maximum call depth"));

        let bad_return = run_output("return 1\n").unwrap_err();
        assert!(bad_return
            .message
            .contains("'return' can only be used inside a function"));

        let bad_break = run_output("break\n").unwrap_err();
        assert!(bad_break
            .message
            .contains("'break' can only be used inside a loop"));

        let bad_continue = run_output("continue\n").unwrap_err();
        assert!(bad_continue
            .message
            .contains("'continue' can only be used inside a loop"));

        let oob = run_output("let xs = [1, 2]\nprint(xs[5])\n").unwrap_err();
        assert!(oob.message.contains("out of bounds"));
    }
}
