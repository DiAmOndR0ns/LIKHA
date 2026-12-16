use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::process::Command;

use crate::ast::{BinaryOp, Expr, ExprKind, Literal, LogicalOp, Program, Stmt, StmtKind, UnaryOp};
use crate::target::Target;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlvmError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for LlvmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[line {}, column {}] LLVM codegen error: {}",
            self.line, self.column, self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IrType {
    Number,
    Bool,
    Str,
    Null,
}

#[derive(Debug, Clone)]
enum IrVal {
    Number(String),
    Bool(String),
    Str(String),
    Null,
}

impl IrVal {
    fn ty(&self) -> IrType {
        match self {
            IrVal::Number(_) => IrType::Number,
            IrVal::Bool(_) => IrType::Bool,
            IrVal::Str(_) => IrType::Str,
            IrVal::Null => IrType::Null,
        }
    }
}

#[derive(Debug, Clone)]
struct VarSlot {
    ptr: String,
    ty: IrType,
}

#[derive(Debug, Clone)]
struct LoopLabels {
    continue_label: String,
    end_label: String,
}

pub struct LlvmEmitter {
    target: Target,
    source_name: String,
    globals: Vec<String>,
    string_pool: HashMap<String, String>,
    functions: Vec<String>,
    known_fns: HashMap<String, usize>,
    next_tmp: usize,
    next_label: usize,
    scopes: Vec<HashMap<String, VarSlot>>,
    loops: Vec<LoopLabels>,
    body: Vec<String>,
    terminated: bool,
    in_user_fn: bool,
}

impl LlvmEmitter {
    pub fn new(target: Target, source_name: impl Into<String>) -> Self {
        Self {
            target,
            source_name: source_name.into(),
            globals: Vec::new(),
            string_pool: HashMap::new(),
            functions: Vec::new(),
            known_fns: HashMap::new(),
            next_tmp: 0,
            next_label: 0,
            scopes: vec![HashMap::new()],
            loops: Vec::new(),
            body: Vec::new(),
            terminated: false,
            in_user_fn: false,
        }
    }

    pub fn emit_program(mut self, program: &Program) -> Result<String, LlvmError> {
        // First pass: register top-level function declarations.
        for stmt in &program.statements {
            if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
                self.known_fns.insert(name.clone(), params.len());
            }
        }

        // Second pass: emit top-level function definitions.
        for stmt in &program.statements {
            if let StmtKind::FnDecl { name, params, body } = &stmt.kind {
                self.emit_function(name, params, body)?;
            }
        }

        // Third pass: emit `@main` for top-level statements.
        self.body.clear();
        self.scopes = vec![HashMap::new()];
        self.loops.clear();
        self.terminated = false;
        self.in_user_fn = false;

        for stmt in &program.statements {
            if matches!(stmt.kind, StmtKind::FnDecl { .. }) {
                continue;
            }
            if !self.terminated {
                self.emit_stmt(stmt)?;
            }
        }

        if !self.terminated {
            self.body.push("  ret i32 0".to_string());
        }

        let main_body = std::mem::take(&mut self.body);
        Ok(self.assemble_module(&main_body))
    }

    fn assemble_module(&self, main_body: &[String]) -> String {
        let mut out = String::new();
        out.push_str(&format!("; ModuleID = '{}'\n", self.source_name));
        out.push_str(&format!("source_filename = \"{}\"\n", self.source_name));
        out.push_str(&format!(
            "target datalayout = \"{}\"\n",
            self.target.llvm_datalayout()
        ));
        out.push_str(&format!("target triple = \"{}\"\n\n", self.target.triple()));

        out.push_str("declare i32 @printf(ptr, ...)\n");
        out.push_str("declare i64 @strlen(ptr)\n");
        out.push_str("declare i32 @strcmp(ptr, ptr)\n");
        out.push_str("declare double @llvm.fabs.f64(double)\n\n");
        out.push_str("@.fmt_num = private unnamed_addr constant [7 x i8] c\"%.15g\\0A\\00\"\n");
        out.push_str("@.fmt_str = private unnamed_addr constant [4 x i8] c\"%s\\0A\\00\"\n");
        out.push_str("@.fmt_true = private unnamed_addr constant [6 x i8] c\"true\\0A\\00\"\n");
        out.push_str("@.fmt_false = private unnamed_addr constant [7 x i8] c\"false\\0A\\00\"\n");
        out.push_str("@.fmt_null = private unnamed_addr constant [6 x i8] c\"null\\0A\\00\"\n");

        for g in &self.globals {
            out.push_str(g);
            out.push('\n');
        }
        out.push('\n');

        for func in &self.functions {
            out.push_str(func);
            out.push('\n');
        }

        out.push_str("define i32 @main() {\n");
        out.push_str("entry:\n");
        for line in main_body {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("}\n");
        out
    }

    fn emit_function(
        &mut self,
        name: &str,
        params: &[String],
        stmts: &[Stmt],
    ) -> Result<(), LlvmError> {
        let saved_body = std::mem::take(&mut self.body);
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_loops = std::mem::take(&mut self.loops);
        let saved_term = self.terminated;
        let saved_in_fn = self.in_user_fn;

        self.scopes = vec![HashMap::new()];
        self.loops = Vec::new();
        self.terminated = false;
        self.in_user_fn = true;

        let param_sig: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, _)| format!("double %arg{}", i))
            .collect();

        for (i, param_name) in params.iter().enumerate() {
            let slot = self.fresh_tmp("param");
            self.body.push(format!("  {} = alloca double", slot));
            self.body
                .push(format!("  store double %arg{}, ptr {}", i, slot));
            self.define_var(
                param_name.clone(),
                VarSlot {
                    ptr: slot,
                    ty: IrType::Number,
                },
            );
        }

        for stmt in stmts {
            if !self.terminated {
                self.emit_stmt(stmt)?;
            }
        }

        if !self.terminated {
            self.body.push("  ret double 0.0".to_string());
        }

        let mut func_text = String::new();
        func_text.push_str(&format!(
            "define double @likha_fn_{}({}) {{\nentry:\n",
            sanitize_ident(name),
            param_sig.join(", ")
        ));
        for line in &self.body {
            func_text.push_str(line);
            func_text.push('\n');
        }
        func_text.push_str("}\n");
        self.functions.push(func_text);

        self.body = saved_body;
        self.scopes = saved_scopes;
        self.loops = saved_loops;
        self.terminated = saved_term;
        self.in_user_fn = saved_in_fn;
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), LlvmError> {
        match &stmt.kind {
            StmtKind::Let { name, value } => {
                let val = self.emit_expr(value)?;
                let slot = self.fresh_tmp("var");
                match &val {
                    IrVal::Number(reg) => {
                        self.body.push(format!("  {} = alloca double", slot));
                        self.body
                            .push(format!("  store double {}, ptr {}", reg, slot));
                    }
                    IrVal::Bool(reg) => {
                        self.body.push(format!("  {} = alloca i1", slot));
                        self.body.push(format!("  store i1 {}, ptr {}", reg, slot));
                    }
                    IrVal::Str(reg) => {
                        self.body.push(format!("  {} = alloca ptr", slot));
                        self.body.push(format!("  store ptr {}, ptr {}", reg, slot));
                    }
                    IrVal::Null => {
                        self.body.push(format!("  {} = alloca double", slot));
                        self.body.push(format!("  store double 0.0, ptr {}", slot));
                    }
                }
                self.define_var(
                    name.clone(),
                    VarSlot {
                        ptr: slot,
                        ty: val.ty(),
                    },
                );
                Ok(())
            }
            StmtKind::Assign { name, value } => {
                let val = self.emit_expr(value)?;
                let slot = self.lookup_var(name).ok_or_else(|| LlvmError {
                    message: format!("Undefined variable '{}'.", name),
                    line: stmt.line,
                    column: stmt.column,
                })?;
                if slot.ty != val.ty() {
                    return Err(LlvmError {
                        message: format!(
                            "LLVM IR backend does not yet support changing variable '{}' type dynamically; use '--emit exe' for full dynamic Likha programs.",
                            name
                        ),
                        line: stmt.line,
                        column: stmt.column,
                    });
                }
                match val {
                    IrVal::Number(reg) => self
                        .body
                        .push(format!("  store double {}, ptr {}", reg, slot.ptr)),
                    IrVal::Bool(reg) => self
                        .body
                        .push(format!("  store i1 {}, ptr {}", reg, slot.ptr)),
                    IrVal::Str(reg) => self
                        .body
                        .push(format!("  store ptr {}, ptr {}", reg, slot.ptr)),
                    IrVal::Null => {}
                }
                Ok(())
            }
            StmtKind::CompoundAssign { name, op, value } => {
                let slot = self.lookup_var(name).ok_or_else(|| LlvmError {
                    message: format!("Undefined variable '{}'.", name),
                    line: stmt.line,
                    column: stmt.column,
                })?;
                if slot.ty != IrType::Number {
                    return Err(LlvmError {
                        message: "LLVM IR compound assignment currently supports Numbers only; use '--emit exe' for dynamic types.".to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                }
                let lhs_reg = self.fresh_tmp("load");
                self.body
                    .push(format!("  {} = load double, ptr {}", lhs_reg, slot.ptr));
                let rhs = self.emit_expr(value)?;
                let res = self.emit_binary_vals(
                    *op,
                    IrVal::Number(lhs_reg),
                    rhs,
                    stmt.line,
                    stmt.column,
                )?;
                match res {
                    IrVal::Number(reg) => {
                        self.body
                            .push(format!("  store double {}, ptr {}", reg, slot.ptr));
                        Ok(())
                    }
                    _ => Err(LlvmError {
                        message: "Compound assignment must produce a Number in LLVM IR backend."
                            .to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    }),
                }
            }
            StmtKind::Print { value } => {
                let val = self.emit_expr(value)?;
                let call = self.fresh_tmp("pr");
                match val {
                    IrVal::Number(reg) => {
                        self.body.push(format!(
                            "  {} = call i32 (ptr, ...) @printf(ptr @.fmt_num, double {})",
                            call, reg
                        ));
                    }
                    IrVal::Str(reg) => {
                        self.body.push(format!(
                            "  {} = call i32 (ptr, ...) @printf(ptr @.fmt_str, ptr {})",
                            call, reg
                        ));
                    }
                    IrVal::Bool(reg) => {
                        let sel = self.fresh_tmp("bstr");
                        self.body.push(format!(
                            "  {} = select i1 {}, ptr @.fmt_true, ptr @.fmt_false",
                            sel, reg
                        ));
                        self.body.push(format!(
                            "  {} = call i32 (ptr, ...) @printf(ptr {})",
                            call, sel
                        ));
                    }
                    IrVal::Null => {
                        self.body.push(format!(
                            "  {} = call i32 (ptr, ...) @printf(ptr @.fmt_null)",
                            call
                        ));
                    }
                }
                Ok(())
            }
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond_val = self.emit_expr(condition)?;
                let cond_i1 = self.emit_truthy_i1(&cond_val);
                let then_lbl = self.fresh_label("if.then");
                let else_lbl = self.fresh_label("if.else");
                let end_lbl = self.fresh_label("if.end");

                if else_branch.is_some() {
                    self.body.push(format!(
                        "  br i1 {}, label %{}, label %{}",
                        cond_i1, then_lbl, else_lbl
                    ));
                } else {
                    self.body.push(format!(
                        "  br i1 {}, label %{}, label %{}",
                        cond_i1, then_lbl, end_lbl
                    ));
                }

                // Then block
                self.body.push(format!("{}:", then_lbl));
                self.terminated = false;
                self.scopes.push(HashMap::new());
                for s in then_branch {
                    if !self.terminated {
                        self.emit_stmt(s)?;
                    }
                }
                self.scopes.pop();
                let then_term = self.terminated;
                if !then_term {
                    self.body.push(format!("  br label %{}", end_lbl));
                }

                // Else block
                let else_term = if let Some(else_stmts) = else_branch {
                    self.body.push(format!("{}:", else_lbl));
                    self.terminated = false;
                    self.scopes.push(HashMap::new());
                    for s in else_stmts {
                        if !self.terminated {
                            self.emit_stmt(s)?;
                        }
                    }
                    self.scopes.pop();
                    let t = self.terminated;
                    if !t {
                        self.body.push(format!("  br label %{}", end_lbl));
                    }
                    t
                } else {
                    false
                };

                if then_term && else_term {
                    self.terminated = true;
                } else {
                    self.body.push(format!("{}:", end_lbl));
                    self.terminated = false;
                }
                Ok(())
            }
            StmtKind::While { condition, body } => {
                let cond_lbl = self.fresh_label("while.cond");
                let body_lbl = self.fresh_label("while.body");
                let end_lbl = self.fresh_label("while.end");

                self.body.push(format!("  br label %{}", cond_lbl));
                self.body.push(format!("{}:", cond_lbl));
                self.terminated = false;

                let cond_val = self.emit_expr(condition)?;
                let cond_i1 = self.emit_truthy_i1(&cond_val);
                self.body.push(format!(
                    "  br i1 {}, label %{}, label %{}",
                    cond_i1, body_lbl, end_lbl
                ));

                self.body.push(format!("{}:", body_lbl));
                self.terminated = false;
                self.loops.push(LoopLabels {
                    continue_label: cond_lbl.clone(),
                    end_label: end_lbl.clone(),
                });
                self.scopes.push(HashMap::new());
                for s in body {
                    if !self.terminated {
                        self.emit_stmt(s)?;
                    }
                }
                self.scopes.pop();
                self.loops.pop();

                if !self.terminated {
                    self.body.push(format!("  br label %{}", cond_lbl));
                }

                self.body.push(format!("{}:", end_lbl));
                self.terminated = false;
                Ok(())
            }
            StmtKind::Break => {
                let target = self
                    .loops
                    .last()
                    .ok_or_else(|| LlvmError {
                        message: "'break' can only be used inside a loop.".to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    })?
                    .end_label
                    .clone();
                self.body.push(format!("  br label %{}", target));
                self.terminated = true;
                Ok(())
            }
            StmtKind::Continue => {
                let target = self
                    .loops
                    .last()
                    .ok_or_else(|| LlvmError {
                        message: "'continue' can only be used inside a loop.".to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    })?
                    .continue_label
                    .clone();
                self.body.push(format!("  br label %{}", target));
                self.terminated = true;
                Ok(())
            }
            StmtKind::Return { value } => {
                if !self.in_user_fn {
                    return Err(LlvmError {
                        message: "'return' can only be used inside a function.".to_string(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                }
                let reg = match value {
                    Some(expr) => match self.emit_expr(expr)? {
                        IrVal::Number(r) => r,
                        IrVal::Bool(b) => {
                            let r = self.fresh_tmp("b2d");
                            self.body.push(format!("  {} = uitofp i1 {} to double", r, b));
                            r
                        }
                        IrVal::Null => "0.0".to_string(),
                        IrVal::Str(_) => {
                            return Err(LlvmError {
                                message: "LLVM IR backend currently supports numeric function returns; use '--emit exe' for dynamic return types.".to_string(),
                                line: stmt.line,
                                column: stmt.column,
                            })
                        }
                    },
                    None => "0.0".to_string(),
                };
                self.body.push(format!("  ret double {}", reg));
                self.terminated = true;
                Ok(())
            }
            StmtKind::Expr(expr) => {
                let _ = self.emit_expr(expr)?;
                Ok(())
            }
            StmtKind::FnDecl { .. } => Err(LlvmError {
                message: "Nested functions/closures require the Likha VM runtime; use '--emit exe' to build a standalone native executable.".to_string(),
                line: stmt.line,
                column: stmt.column,
            }),
            StmtKind::For {
                var,
                iterable,
                body,
            } => self.emit_for_range_stmt(var, iterable, body, stmt.line, stmt.column),
            StmtKind::ForDestructure { .. }
            | StmtKind::LetDestructure { .. }
            | StmtKind::IndexAssign { .. }
            | StmtKind::IndexCompoundAssign { .. }
            | StmtKind::PropAssign { .. }
            | StmtKind::PropCompoundAssign { .. }
            | StmtKind::ClassDecl { .. }
            | StmtKind::TryCatch { .. }
            | StmtKind::Import { .. } => Err(LlvmError {
                message: "Dynamic collections, classes, 'for..in', and 'try/catch' require the Likha VM runtime; use '--emit exe' to build a standalone native executable.".to_string(),
                line: stmt.line,
                column: stmt.column,
            }),
        }
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<IrVal, LlvmError> {
        match &expr.kind {
            ExprKind::Literal(lit) => match lit {
                Literal::Number(n) => Ok(IrVal::Number(format_llvm_f64(*n))),
                Literal::Bool(true) => Ok(IrVal::Bool("true".to_string())),
                Literal::Bool(false) => Ok(IrVal::Bool("false".to_string())),
                Literal::Null => Ok(IrVal::Null),
                Literal::String(s) => Ok(IrVal::Str(self.intern_string(s))),
            },
            ExprKind::Identifier(name) => {
                let slot = self.lookup_var(name).ok_or_else(|| LlvmError {
                    message: format!("Undefined variable '{}'.", name),
                    line: expr.line,
                    column: expr.column,
                })?;
                match slot.ty {
                    IrType::Number => {
                        let reg = self.fresh_tmp("ld");
                        self.body
                            .push(format!("  {} = load double, ptr {}", reg, slot.ptr));
                        Ok(IrVal::Number(reg))
                    }
                    IrType::Bool => {
                        let reg = self.fresh_tmp("ld");
                        self.body
                            .push(format!("  {} = load i1, ptr {}", reg, slot.ptr));
                        Ok(IrVal::Bool(reg))
                    }
                    IrType::Str => {
                        let reg = self.fresh_tmp("ld");
                        self.body
                            .push(format!("  {} = load ptr, ptr {}", reg, slot.ptr));
                        Ok(IrVal::Str(reg))
                    }
                    IrType::Null => Ok(IrVal::Null),
                }
            }
            ExprKind::Unary { op, right } => {
                let val = self.emit_expr(right)?;
                match op {
                    UnaryOp::Negate => match val {
                        IrVal::Number(reg) => {
                            let out = self.fresh_tmp("neg");
                            self.body.push(format!("  {} = fneg double {}", out, reg));
                            Ok(IrVal::Number(out))
                        }
                        _ => Err(LlvmError {
                            message: "Unary '-' requires a Number.".to_string(),
                            line: expr.line,
                            column: expr.column,
                        }),
                    },
                    UnaryOp::Not => {
                        let b = self.emit_truthy_i1(&val);
                        let out = self.fresh_tmp("not");
                        self.body.push(format!("  {} = xor i1 {}, true", out, b));
                        Ok(IrVal::Bool(out))
                    }
                }
            }
            ExprKind::Binary { left, op, right } => {
                let l = self.emit_expr(left)?;
                let r = self.emit_expr(right)?;
                self.emit_binary_vals(*op, l, r, expr.line, expr.column)
            }
            ExprKind::Logical { left, op, right } => {
                let l_val = self.emit_expr(left)?;
                let l_i1 = self.emit_truthy_i1(&l_val);
                let rhs_lbl = self.fresh_label("logic.rhs");
                let merge_lbl = self.fresh_label("logic.end");

                let slot = self.fresh_tmp("logic.slot");
                self.body.push(format!("  {} = alloca i1", slot));
                self.body
                    .push(format!("  store i1 {}, ptr {}", l_i1, slot));

                match op {
                    LogicalOp::And => self.body.push(format!(
                        "  br i1 {}, label %{}, label %{}",
                        l_i1, rhs_lbl, merge_lbl
                    )),
                    LogicalOp::Or => self.body.push(format!(
                        "  br i1 {}, label %{}, label %{}",
                        l_i1, merge_lbl, rhs_lbl
                    )),
                }

                self.body.push(format!("{}:", rhs_lbl));
                let r_val = self.emit_expr(right)?;
                let r_i1 = self.emit_truthy_i1(&r_val);
                self.body
                    .push(format!("  store i1 {}, ptr {}", r_i1, slot));
                self.body.push(format!("  br label %{}", merge_lbl));

                self.body.push(format!("{}:", merge_lbl));
                let res = self.fresh_tmp("logic.res");
                self.body
                    .push(format!("  {} = load i1, ptr {}", res, slot));
                Ok(IrVal::Bool(res))
            }
            ExprKind::Call { callee, args } => {
                let fn_name = match &callee.kind {
                    ExprKind::Identifier(name) => name.as_str(),
                    _ => {
                        return Err(LlvmError {
                            message: "Indirect/closure calls require the Likha VM runtime; use '--emit exe'.".to_string(),
                            line: expr.line,
                            column: expr.column,
                        })
                    }
                };
                if let Some(intrinsic_val) =
                    self.try_emit_builtin_intrinsic(fn_name, args, expr.line, expr.column)?
                {
                    return Ok(intrinsic_val);
                }
                let expected = self.known_fns.get(fn_name).copied().ok_or_else(|| LlvmError {
                    message: format!(
                        "Function '{}' is not a static Likha function (built-ins/closures require '--emit exe').",
                        fn_name
                    ),
                    line: expr.line,
                    column: expr.column,
                })?;
                if args.len() != expected {
                    return Err(LlvmError {
                        message: format!(
                            "Function '{}' expects {} argument(s), got {}.",
                            fn_name,
                            expected,
                            args.len()
                        ),
                        line: expr.line,
                        column: expr.column,
                    });
                }
                let mut arg_regs = Vec::with_capacity(args.len());
                for arg in args {
                    match self.emit_expr(arg)? {
                        IrVal::Number(r) => arg_regs.push(format!("double {}", r)),
                        _ => {
                            return Err(LlvmError {
                                message: "LLVM IR backend currently supports numeric function arguments; use '--emit exe' for dynamic values.".to_string(),
                                line: arg.line,
                                column: arg.column,
                            })
                        }
                    }
                }
                let out = self.fresh_tmp("call");
                self.body.push(format!(
                    "  {} = call double @likha_fn_{}({})",
                    out,
                    sanitize_ident(fn_name),
                    arg_regs.join(", ")
                ));
                Ok(IrVal::Number(out))
            }
            ExprKind::List(_)
            | ExprKind::Tuple(_)
            | ExprKind::Dict(_)
            | ExprKind::Lambda { .. }
            | ExprKind::Index { .. }
            | ExprKind::GetProp { .. }
            | ExprKind::SuperProp { .. }
            | ExprKind::MakeModule { .. } => {
                Err(LlvmError {
                    message: "Lists, dicts, classes, properties, indexing, and lambdas require the Likha VM runtime; use '--emit exe' to produce a standalone native executable.".to_string(),
                    line: expr.line,
                    column: expr.column,
                })
            }
        }
    }

    fn emit_binary_vals(
        &mut self,
        op: BinaryOp,
        left: IrVal,
        right: IrVal,
        line: usize,
        column: usize,
    ) -> Result<IrVal, LlvmError> {
        match (left, right) {
            (IrVal::Number(l), IrVal::Number(r)) => match op {
                BinaryOp::Add => {
                    let out = self.fresh_tmp("add");
                    self.body
                        .push(format!("  {} = fadd double {}, {}", out, l, r));
                    Ok(IrVal::Number(out))
                }
                BinaryOp::Sub => {
                    let out = self.fresh_tmp("sub");
                    self.body
                        .push(format!("  {} = fsub double {}, {}", out, l, r));
                    Ok(IrVal::Number(out))
                }
                BinaryOp::Mul => {
                    let out = self.fresh_tmp("mul");
                    self.body
                        .push(format!("  {} = fmul double {}, {}", out, l, r));
                    Ok(IrVal::Number(out))
                }
                BinaryOp::Div => {
                    let out = self.fresh_tmp("div");
                    self.body
                        .push(format!("  {} = fdiv double {}, {}", out, l, r));
                    Ok(IrVal::Number(out))
                }
                BinaryOp::Mod => {
                    let out = self.fresh_tmp("rem");
                    self.body
                        .push(format!("  {} = frem double {}, {}", out, l, r));
                    Ok(IrVal::Number(out))
                }
                BinaryOp::EqualEqual => self.emit_fcmp("oeq", &l, &r),
                BinaryOp::BangEqual => self.emit_fcmp("one", &l, &r),
                BinaryOp::Less => self.emit_fcmp("olt", &l, &r),
                BinaryOp::LessEqual => self.emit_fcmp("ole", &l, &r),
                BinaryOp::Greater => self.emit_fcmp("ogt", &l, &r),
                BinaryOp::GreaterEqual => self.emit_fcmp("oge", &l, &r),
                BinaryOp::In => Err(LlvmError {
                    message: "'in' requires the dynamic runtime; use '--emit exe'.".to_string(),
                    line,
                    column,
                }),
            },
            (IrVal::Bool(l), IrVal::Bool(r)) => match op {
                BinaryOp::EqualEqual => {
                    let out = self.fresh_tmp("beq");
                    self.body
                        .push(format!("  {} = icmp eq i1 {}, {}", out, l, r));
                    Ok(IrVal::Bool(out))
                }
                BinaryOp::BangEqual => {
                    let out = self.fresh_tmp("bne");
                    self.body
                        .push(format!("  {} = icmp ne i1 {}, {}", out, l, r));
                    Ok(IrVal::Bool(out))
                }
                _ => Err(LlvmError {
                    message: "Unsupported operator on Booleans in LLVM IR backend.".to_string(),
                    line,
                    column,
                }),
            },
            (IrVal::Str(l), IrVal::Str(r)) => match op {
                BinaryOp::EqualEqual => {
                    let cmp = self.fresh_tmp("strcmp");
                    let out = self.fresh_tmp("streq");
                    self.body
                        .push(format!("  {} = call i32 @strcmp(ptr {}, ptr {})", cmp, l, r));
                    self.body
                        .push(format!("  {} = icmp eq i32 {}, 0", out, cmp));
                    Ok(IrVal::Bool(out))
                }
                BinaryOp::BangEqual => {
                    let cmp = self.fresh_tmp("strcmp");
                    let out = self.fresh_tmp("strne");
                    self.body
                        .push(format!("  {} = call i32 @strcmp(ptr {}, ptr {})", cmp, l, r));
                    self.body
                        .push(format!("  {} = icmp ne i32 {}, 0", out, cmp));
                    Ok(IrVal::Bool(out))
                }
                _ => Err(LlvmError {
                    message: "Dynamic string concatenation/ordering requires the Likha VM runtime; use '--emit exe'.".to_string(),
                    line,
                    column,
                }),
            },
            _ => Err(LlvmError {
                message: "Dynamic string/mixed binary operations require the Likha VM runtime; use '--emit exe'.".to_string(),
                line,
                column,
            }),
        }
    }

    fn emit_for_range_stmt(
        &mut self,
        var: &str,
        iterable: &Expr,
        body: &[Stmt],
        line: usize,
        column: usize,
    ) -> Result<(), LlvmError> {
        let range_args = match &iterable.kind {
            ExprKind::Call { callee, args }
                if matches!(&callee.kind, ExprKind::Identifier(n) if n == "range")
                    && (1..=3).contains(&args.len()) =>
            {
                args
            }
            _ => {
                return Err(LlvmError {
                    message: "LLVM IR backend supports 'for x in range(...)' loops; dynamic iterables require '--emit exe'.".to_string(),
                    line,
                    column,
                })
            }
        };

        let expect_num = |val: IrVal| -> Result<String, LlvmError> {
            match val {
                IrVal::Number(r) => Ok(r),
                _ => Err(LlvmError {
                    message: "range() arguments in LLVM IR backend must be Numbers.".to_string(),
                    line,
                    column,
                }),
            }
        };

        let (start_reg, stop_reg, step_reg) = match range_args.len() {
            1 => (
                "0.0".to_string(),
                expect_num(self.emit_expr(&range_args[0])?)?,
                "1.0".to_string(),
            ),
            2 => (
                expect_num(self.emit_expr(&range_args[0])?)?,
                expect_num(self.emit_expr(&range_args[1])?)?,
                "1.0".to_string(),
            ),
            _ => (
                expect_num(self.emit_expr(&range_args[0])?)?,
                expect_num(self.emit_expr(&range_args[1])?)?,
                expect_num(self.emit_expr(&range_args[2])?)?,
            ),
        };

        let idx_slot = self.fresh_tmp("for.i");
        self.body.push(format!("  {} = alloca double", idx_slot));
        self.body
            .push(format!("  store double {}, ptr {}", start_reg, idx_slot));

        let cond_lbl = self.fresh_label("for.cond");
        let body_lbl = self.fresh_label("for.body");
        let step_lbl = self.fresh_label("for.step");
        let end_lbl = self.fresh_label("for.end");

        let pos_step = self.fresh_tmp("step.pos");
        self.body.push(format!(
            "  {} = fcmp ogt double {}, 0.0",
            pos_step, step_reg
        ));

        self.body.push(format!("  br label %{}", cond_lbl));
        self.body.push(format!("{}:", cond_lbl));
        self.terminated = false;

        let cur = self.fresh_tmp("for.cur");
        let cmp_lt = self.fresh_tmp("for.lt");
        let cmp_gt = self.fresh_tmp("for.gt");
        let cond = self.fresh_tmp("for.cmp");
        self.body
            .push(format!("  {} = load double, ptr {}", cur, idx_slot));
        self.body.push(format!(
            "  {} = fcmp olt double {}, {}",
            cmp_lt, cur, stop_reg
        ));
        self.body.push(format!(
            "  {} = fcmp ogt double {}, {}",
            cmp_gt, cur, stop_reg
        ));
        self.body.push(format!(
            "  {} = select i1 {}, i1 {}, i1 {}",
            cond, pos_step, cmp_lt, cmp_gt
        ));
        self.body.push(format!(
            "  br i1 {}, label %{}, label %{}",
            cond, body_lbl, end_lbl
        ));

        self.body.push(format!("{}:", body_lbl));
        self.terminated = false;
        self.loops.push(LoopLabels {
            continue_label: step_lbl.clone(),
            end_label: end_lbl.clone(),
        });
        self.scopes.push(HashMap::new());
        self.define_var(
            var.to_string(),
            VarSlot {
                ptr: idx_slot.clone(),
                ty: IrType::Number,
            },
        );
        for s in body {
            if !self.terminated {
                self.emit_stmt(s)?;
            }
        }
        self.scopes.pop();
        self.loops.pop();
        if !self.terminated {
            self.body.push(format!("  br label %{}", step_lbl));
        }

        self.body.push(format!("{}:", step_lbl));
        self.terminated = false;
        let cur2 = self.fresh_tmp("for.cur2");
        let next = self.fresh_tmp("for.next");
        self.body
            .push(format!("  {} = load double, ptr {}", cur2, idx_slot));
        self.body
            .push(format!("  {} = fadd double {}, {}", next, cur2, step_reg));
        self.body
            .push(format!("  store double {}, ptr {}", next, idx_slot));
        self.body.push(format!("  br label %{}", cond_lbl));

        self.body.push(format!("{}:", end_lbl));
        self.terminated = false;
        Ok(())
    }

    fn try_emit_builtin_intrinsic(
        &mut self,
        name: &str,
        args: &[Expr],
        line: usize,
        column: usize,
    ) -> Result<Option<IrVal>, LlvmError> {
        match name {
            "abs" if args.len() == 1 => {
                let val = self.emit_expr(&args[0])?;
                match val {
                    IrVal::Number(r) => {
                        let out = self.fresh_tmp("abs");
                        self.body.push(format!(
                            "  {} = call double @llvm.fabs.f64(double {})",
                            out, r
                        ));
                        Ok(Some(IrVal::Number(out)))
                    }
                    _ => Err(LlvmError {
                        message: "abs() requires a Number in LLVM IR backend.".to_string(),
                        line,
                        column,
                    }),
                }
            }
            "min" | "max" if args.len() >= 2 => {
                let is_min = name == "min";
                let first = self.emit_expr(&args[0])?;
                let mut acc = match first {
                    IrVal::Number(r) => r,
                    _ => {
                        return Err(LlvmError {
                            message: format!(
                                "{}() requires Number arguments in LLVM IR backend.",
                                name
                            ),
                            line,
                            column,
                        })
                    }
                };
                for arg in &args[1..] {
                    let next = match self.emit_expr(arg)? {
                        IrVal::Number(r) => r,
                        _ => {
                            return Err(LlvmError {
                                message: format!(
                                    "{}() requires Number arguments in LLVM IR backend.",
                                    name
                                ),
                                line,
                                column,
                            })
                        }
                    };
                    let cmp = self.fresh_tmp("ext.cmp");
                    let sel = self.fresh_tmp("ext.sel");
                    let pred = if is_min { "olt" } else { "ogt" };
                    self.body.push(format!(
                        "  {} = fcmp {} double {}, {}",
                        cmp, pred, next, acc
                    ));
                    self.body.push(format!(
                        "  {} = select i1 {}, double {}, double {}",
                        sel, cmp, next, acc
                    ));
                    acc = sel;
                }
                Ok(Some(IrVal::Number(acc)))
            }
            "len" if args.len() == 1 => {
                let val = self.emit_expr(&args[0])?;
                match val {
                    IrVal::Str(ptr) => {
                        let raw = self.fresh_tmp("strlen");
                        let out = self.fresh_tmp("len.f");
                        self.body
                            .push(format!("  {} = call i64 @strlen(ptr {})", raw, ptr));
                        self.body
                            .push(format!("  {} = uitofp i64 {} to double", out, raw));
                        Ok(Some(IrVal::Number(out)))
                    }
                    _ => Err(LlvmError {
                        message: "len() in LLVM IR backend supports Strings; dynamic collections require '--emit exe'.".to_string(),
                        line,
                        column,
                    }),
                }
            }
            _ => Ok(None),
        }
    }

    fn emit_fcmp(&mut self, pred: &str, l: &str, r: &str) -> Result<IrVal, LlvmError> {
        let out = self.fresh_tmp("cmp");
        self.body
            .push(format!("  {} = fcmp {} double {}, {}", out, pred, l, r));
        Ok(IrVal::Bool(out))
    }

    fn emit_truthy_i1(&mut self, val: &IrVal) -> String {
        match val {
            IrVal::Bool(reg) => reg.clone(),
            IrVal::Number(reg) => {
                let out = self.fresh_tmp("truthy");
                self.body
                    .push(format!("  {} = fcmp one double {}, 0.0", out, reg));
                out
            }
            IrVal::Str(_) => "true".to_string(),
            IrVal::Null => "false".to_string(),
        }
    }

    fn intern_string(&mut self, value: &str) -> String {
        if let Some(existing) = self.string_pool.get(value) {
            return existing.clone();
        }
        let name = format!("@.str.{}", self.string_pool.len());
        let escaped = escape_llvm_bytes(value.as_bytes());
        let byte_len = value.len() + 1;
        self.globals.push(format!(
            "{} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
            name, byte_len, escaped
        ));
        self.string_pool.insert(value.to_string(), name.clone());
        name
    }

    fn fresh_tmp(&mut self, prefix: &str) -> String {
        let id = self.next_tmp;
        self.next_tmp += 1;
        format!("%{}.{}", prefix, id)
    }

    fn fresh_label(&mut self, prefix: &str) -> String {
        let id = self.next_label;
        self.next_label += 1;
        format!("{}.{}", prefix, id)
    }

    fn define_var(&mut self, name: String, slot: VarSlot) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, slot);
        }
    }

    fn lookup_var(&self, name: &str) -> Option<VarSlot> {
        for scope in self.scopes.iter().rev() {
            if let Some(slot) = scope.get(name) {
                return Some(slot.clone());
            }
        }
        None
    }
}

/// Invokes system `clang` (if installed) to compile an emitted `.ll` file into a native binary.
pub fn compile_ll_with_clang(
    ll_path: &Path,
    output_exe: &Path,
    target: Target,
    optimize: bool,
) -> Result<(), String> {
    let mut cmd = Command::new("clang");
    cmd.arg(ll_path).arg("-o").arg(output_exe);
    if optimize {
        cmd.arg("-O2");
    }
    if target != Target::LbcVm && target != Target::host() {
        cmd.arg(format!("--target={}", target.triple()));
    }

    let output = cmd.output().map_err(|err| {
        format!(
            "Failed to invoke 'clang' ({}). Install LLVM/Clang to use '--emit llvm-exe', or use '--emit exe' for zero-dependency standalone executables.",
            err
        )
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("clang failed:\n{}", stderr.trim()));
    }
    Ok(())
}

fn format_llvm_f64(n: f64) -> String {
    if n.fract() == 0.0 && n.is_finite() {
        format!("{:.1}", n)
    } else {
        format!("{:?}", n)
    }
}

fn escape_llvm_bytes(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\5C"),
            b'"' => out.push_str("\\22"),
            0x20..=0x7E => out.push(b as char),
            other => out.push_str(&format!("\\{:02X}", other)),
        }
    }
    out
}

fn sanitize_ident(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn emit(source: &str, target: Target) -> Result<String, LlvmError> {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        let program = Parser::new(tokens).parse().expect("parse failed");
        LlvmEmitter::new(target, "test.src").emit_program(&program)
    }

    #[test]
    fn emits_valid_llvm_ir_for_arithmetic_loops_and_functions() {
        let src = "\
fn fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

let i = 0
while i < 5:
    print(fib(i))
    i += 1
print(\"done\")
";
        let ir = emit(src, Target::WindowsX64Msvc).expect("llvm emit failed");
        assert!(ir.contains("target triple = \"x86_64-pc-windows-msvc\""));
        assert!(ir.contains("define double @likha_fn_fib(double %arg0)"));
        assert!(ir.contains("call double @likha_fn_fib("));
        assert!(ir.contains("define i32 @main()"));
        assert!(ir.contains("declare i32 @printf(ptr, ...)"));
        assert!(ir.contains("c\"done\\00\""));
    }

    #[test]
    fn emits_different_target_triples_for_linux_and_macos() {
        let src = "print(1 + 2)\n";
        let linux_ir = emit(src, Target::LinuxX64Gnu).unwrap();
        assert!(linux_ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));

        let mac_ir = emit(src, Target::MacosArm64).unwrap();
        assert!(mac_ir.contains("target triple = \"aarch64-apple-darwin\""));
    }

    #[test]
    fn reports_clear_error_for_dynamic_features_in_llvm_ir() {
        let err = emit("let xs = [1, 2, 3]\nprint(xs)\n", Target::WindowsX64Msvc).unwrap_err();
        assert!(err.message.contains("--emit exe"));
    }
}
