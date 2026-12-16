use std::collections::HashMap;
use std::fmt;

use crate::ast::{Expr, ExprKind, Program, Stmt, StmtKind};
use crate::diagnostic::suggest_similar;
use crate::value::Builtin;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[line {}, column {}] Semantic error: {}",
            self.line, self.column, self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arity {
    Exact(usize),
    Range(usize, usize),
    AtLeast(usize),
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct Binding {
    arity: Arity,
}

pub struct SemanticAnalyzer {
    scopes: Vec<HashMap<String, Binding>>,
    fn_depth: usize,
    loop_depth: usize,
    class_has_super: Vec<bool>,
    errors: Vec<SemanticError>,
}

impl SemanticAnalyzer {
    pub fn new() -> Self {
        let mut global = HashMap::new();
        for &builtin in Builtin::all() {
            global.insert(
                builtin.name().to_string(),
                Binding {
                    arity: builtin_arity(builtin),
                },
            );
        }

        Self {
            scopes: vec![global],
            fn_depth: 0,
            loop_depth: 0,
            class_has_super: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub fn analyze(mut self, program: &Program) -> Result<(), Vec<SemanticError>> {
        self.analyze_block_contents(&program.statements);
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors)
        }
    }

    fn analyze_block_contents(&mut self, statements: &[Stmt]) {
        // Pre-register function and class declarations in this scope so self-recursion,
        // mutual recursion, and recursive classes (like tree nodes) validate cleanly.
        for stmt in statements {
            match &stmt.kind {
                StmtKind::FnDecl { name, params, .. } => {
                    self.define(
                        name.clone(),
                        Binding {
                            arity: Arity::Exact(params.len()),
                        },
                    );
                }
                StmtKind::ClassDecl { name, .. } => {
                    self.define(
                        name.clone(),
                        Binding {
                            arity: Arity::Unknown,
                        },
                    );
                }
                _ => {}
            }
        }

        for stmt in statements {
            self.analyze_stmt(stmt);
        }
    }

    fn analyze_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let { name, value } => {
                // Analyze initializer before binding `name` so `let x = x` catches
                // undefined `x` (or resolves to an outer `x` when shadowing).
                self.analyze_expr(value);
                let arity = match &value.kind {
                    ExprKind::Lambda { params, .. } => Arity::Exact(params.len()),
                    _ => Arity::Unknown,
                };
                self.define(name.clone(), Binding { arity });
            }
            StmtKind::LetDestructure { names, value } => {
                self.analyze_expr(value);
                for name in names {
                    self.define(
                        name.clone(),
                        Binding {
                            arity: Arity::Unknown,
                        },
                    );
                }
            }
            StmtKind::Assign { name, value } => {
                self.analyze_expr(value);
                let new_arity = match &value.kind {
                    ExprKind::Lambda { params, .. } => Arity::Exact(params.len()),
                    _ => Arity::Unknown,
                };
                if let Some(binding) = self.lookup_mut(name) {
                    binding.arity = new_arity;
                } else {
                    let hint = self.did_you_mean(name);
                    self.error(
                        stmt.line,
                        stmt.column,
                        format!("Cannot assign to undefined variable '{}'.{}", name, hint),
                    );
                }
            }
            StmtKind::CompoundAssign { name, value, .. } => {
                self.analyze_expr(value);
                if let Some(binding) = self.lookup_mut(name) {
                    binding.arity = Arity::Unknown;
                } else {
                    let hint = self.did_you_mean(name);
                    self.error(
                        stmt.line,
                        stmt.column,
                        format!("Cannot assign to undefined variable '{}'.{}", name, hint),
                    );
                }
            }
            StmtKind::IndexAssign {
                target,
                index,
                value,
            }
            | StmtKind::IndexCompoundAssign {
                target,
                index,
                value,
                ..
            } => {
                self.analyze_expr(target);
                self.analyze_expr(index);
                self.analyze_expr(value);
            }
            StmtKind::PropAssign { object, value, .. }
            | StmtKind::PropCompoundAssign { object, value, .. } => {
                self.analyze_expr(object);
                self.analyze_expr(value);
            }
            StmtKind::Print { value } => {
                self.analyze_expr(value);
            }
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.analyze_expr(condition);
                self.push_scope();
                self.analyze_block_contents(then_branch);
                self.pop_scope();

                if let Some(else_stmts) = else_branch {
                    self.push_scope();
                    self.analyze_block_contents(else_stmts);
                    self.pop_scope();
                }
            }
            StmtKind::While { condition, body } => {
                self.analyze_expr(condition);
                self.loop_depth += 1;
                self.push_scope();
                self.analyze_block_contents(body);
                self.pop_scope();
                self.loop_depth -= 1;
            }
            StmtKind::For {
                var,
                iterable,
                body,
            } => {
                self.analyze_expr(iterable);
                self.loop_depth += 1;
                self.push_scope();
                self.define(
                    var.clone(),
                    Binding {
                        arity: Arity::Unknown,
                    },
                );
                self.analyze_block_contents(body);
                self.pop_scope();
                self.loop_depth -= 1;
            }
            StmtKind::ForDestructure {
                vars,
                iterable,
                body,
            } => {
                self.analyze_expr(iterable);
                self.loop_depth += 1;
                self.push_scope();
                for var in vars {
                    self.define(
                        var.clone(),
                        Binding {
                            arity: Arity::Unknown,
                        },
                    );
                }
                self.analyze_block_contents(body);
                self.pop_scope();
                self.loop_depth -= 1;
            }
            StmtKind::FnDecl { name, params, body } => {
                self.define(
                    name.clone(),
                    Binding {
                        arity: Arity::Exact(params.len()),
                    },
                );

                let saved_loop_depth = self.loop_depth;
                self.loop_depth = 0;
                self.fn_depth += 1;

                self.push_scope();
                self.define_params(params, stmt.line, stmt.column);
                self.analyze_block_contents(body);
                self.pop_scope();

                self.fn_depth -= 1;
                self.loop_depth = saved_loop_depth;
            }
            StmtKind::ClassDecl {
                name,
                superclass,
                methods,
            } => {
                if let Some(parent) = superclass {
                    if parent == name {
                        self.error(
                            stmt.line,
                            stmt.column,
                            format!("Class '{}' cannot inherit from itself.", name),
                        );
                    } else if self.lookup(parent).is_none() {
                        self.error(
                            stmt.line,
                            stmt.column,
                            format!("Undefined superclass '{}'.", parent),
                        );
                    }
                }

                self.define(
                    name.clone(),
                    Binding {
                        arity: Arity::Unknown,
                    },
                );

                self.class_has_super.push(superclass.is_some());
                for method in methods {
                    if method.params.is_empty() {
                        self.error(
                            method.line,
                            method.column,
                            format!(
                                "Method '{}.{}' must accept at least one receiver parameter (e.g. 'self').",
                                name, method.name
                            ),
                        );
                    }
                    let saved_loop_depth = self.loop_depth;
                    self.loop_depth = 0;
                    self.fn_depth += 1;

                    self.push_scope();
                    self.define_params(&method.params, method.line, method.column);
                    self.analyze_block_contents(&method.body);
                    self.pop_scope();

                    self.fn_depth -= 1;
                    self.loop_depth = saved_loop_depth;
                }
                self.class_has_super.pop();
            }
            StmtKind::TryCatch {
                try_body,
                error_var,
                catch_body,
            } => {
                self.push_scope();
                self.analyze_block_contents(try_body);
                self.pop_scope();

                self.push_scope();
                if let Some(err_name) = error_var {
                    self.define(
                        err_name.clone(),
                        Binding {
                            arity: Arity::Unknown,
                        },
                    );
                }
                self.analyze_block_contents(catch_body);
                self.pop_scope();
            }
            StmtKind::Import {
                path,
                alias,
                is_native,
            } => {
                if *is_native {
                    let binding_name = alias.as_ref().unwrap_or(path).clone();
                    self.define(
                        binding_name,
                        Binding {
                            arity: Arity::Unknown,
                        },
                    );
                }
            }
            StmtKind::Return { value } => {
                if self.fn_depth == 0 {
                    self.error(
                        stmt.line,
                        stmt.column,
                        "'return' can only be used inside a function.".to_string(),
                    );
                }
                if let Some(expr) = value {
                    self.analyze_expr(expr);
                }
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    self.error(
                        stmt.line,
                        stmt.column,
                        "'break' can only be used inside a loop.".to_string(),
                    );
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.error(
                        stmt.line,
                        stmt.column,
                        "'continue' can only be used inside a loop.".to_string(),
                    );
                }
            }
            StmtKind::Expr(expr) => {
                self.analyze_expr(expr);
            }
        }
    }

    fn analyze_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Literal(_) => {}
            ExprKind::Identifier(name) => {
                if self.lookup(name).is_none() {
                    let hint = self.did_you_mean(name);
                    self.error(
                        expr.line,
                        expr.column,
                        format!("Undefined variable '{}'.{}", name, hint),
                    );
                }
            }
            ExprKind::List(elements) | ExprKind::Tuple(elements) => {
                for elem in elements {
                    self.analyze_expr(elem);
                }
            }
            ExprKind::Dict(entries) => {
                for (key, value) in entries {
                    self.analyze_expr(key);
                    self.analyze_expr(value);
                }
            }
            ExprKind::Lambda { params, body } => {
                let saved_loop_depth = self.loop_depth;
                self.loop_depth = 0;
                self.fn_depth += 1;

                self.push_scope();
                self.define_params(params, expr.line, expr.column);
                self.analyze_expr(body);
                self.pop_scope();

                self.fn_depth -= 1;
                self.loop_depth = saved_loop_depth;
            }
            ExprKind::Unary { right, .. } => {
                self.analyze_expr(right);
            }
            ExprKind::Binary { left, right, .. } | ExprKind::Logical { left, right, .. } => {
                self.analyze_expr(left);
                self.analyze_expr(right);
            }
            ExprKind::Index { target, index } => {
                self.analyze_expr(target);
                self.analyze_expr(index);
            }
            ExprKind::GetProp { object, .. } => {
                self.analyze_expr(object);
            }
            ExprKind::SuperProp { .. } => match self.class_has_super.last().copied() {
                Some(true) => {}
                Some(false) => {
                    self.error(
                        expr.line,
                        expr.column,
                        "Cannot use 'super' in a class with no superclass.".to_string(),
                    );
                }
                None => {
                    self.error(
                        expr.line,
                        expr.column,
                        "Cannot use 'super' outside of a class.".to_string(),
                    );
                }
            },
            ExprKind::MakeModule { exports, .. } => {
                for (_, val_expr) in exports {
                    self.analyze_expr(val_expr);
                }
            }
            ExprKind::Call { callee, args } => {
                self.analyze_expr(callee);
                for arg in args {
                    self.analyze_expr(arg);
                }
                if let ExprKind::Identifier(name) = &callee.kind {
                    if let Some(binding) = self.lookup(name) {
                        self.check_arity(name, binding.arity, args.len(), expr.line, expr.column);
                    }
                }
            }
        }
    }

    fn define_params(&mut self, params: &[String], line: usize, column: usize) {
        let mut seen = Vec::with_capacity(params.len());
        for param in params {
            if seen.contains(param) {
                self.error(
                    line,
                    column,
                    format!("Duplicate parameter name '{}'.", param),
                );
            } else {
                seen.push(param.clone());
                self.define(
                    param.clone(),
                    Binding {
                        arity: Arity::Unknown,
                    },
                );
            }
        }
    }

    fn check_arity(&mut self, name: &str, expected: Arity, got: usize, line: usize, column: usize) {
        match expected {
            Arity::Exact(n) if got != n => {
                self.error(
                    line,
                    column,
                    format!(
                        "Function '{}' expects {} argument(s), got {}.",
                        name, n, got
                    ),
                );
            }
            Arity::Range(min, max) if got < min || got > max => {
                self.error(
                    line,
                    column,
                    format!(
                        "Function '{}' expects {} to {} argument(s), got {}.",
                        name, min, max, got
                    ),
                );
            }
            Arity::AtLeast(min) if got < min => {
                self.error(
                    line,
                    column,
                    format!(
                        "Function '{}' expects at least {} argument(s), got {}.",
                        name, min, got
                    ),
                );
            }
            _ => {}
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define(&mut self, name: String, binding: Binding) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, binding);
        }
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        for scope in self.scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return Some(*binding);
            }
        }
        None
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut Binding> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(binding) = scope.get_mut(name) {
                return Some(binding);
            }
        }
        None
    }

    fn error(&mut self, line: usize, column: usize, message: String) {
        self.errors.push(SemanticError {
            message,
            line,
            column,
        });
    }

    fn did_you_mean(&self, name: &str) -> String {
        let candidates = self
            .scopes
            .iter()
            .flat_map(|scope| scope.keys().map(String::as_str));
        match suggest_similar(name, candidates) {
            Some(s) => format!(" Did you mean '{}'?", s),
            None => String::new(),
        }
    }
}

impl Default for SemanticAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

fn builtin_arity(builtin: Builtin) -> Arity {
    match builtin {
        Builtin::Args
        | Builtin::Cwd
        | Builtin::TimeMs
        | Builtin::HttpCreateServer
        | Builtin::DtNow
        | Builtin::DtNowMs
        | Builtin::DtNowIso => Arity::Exact(0),
        Builtin::Len
        | Builtin::Str
        | Builtin::Num
        | Builtin::TypeOf
        | Builtin::Pop
        | Builtin::Keys
        | Builtin::Values
        | Builtin::Abs
        | Builtin::ReadFile
        | Builtin::FileExists
        | Builtin::EnvGet
        | Builtin::EnvRequire
        | Builtin::Trim
        | Builtin::Upper
        | Builtin::Lower
        | Builtin::Items
        | Builtin::Enumerate
        | Builtin::Tuple
        | Builtin::List
        | Builtin::JsonParse
        | Builtin::JsonStringify
        | Builtin::ListDir
        | Builtin::MakeDir
        | Builtin::DeleteFile
        | Builtin::Sleep
        | Builtin::Shell
        | Builtin::NativeModule
        | Builtin::DbConnect
        | Builtin::DbBegin
        | Builtin::DbCommit
        | Builtin::DbRollback
        | Builtin::DbClose
        | Builtin::DbIsOpen
        | Builtin::DbLastInsertId
        | Builtin::DbCheckpoint
        | Builtin::DbTables
        | Builtin::HttpServerRoutes
        | Builtin::HttpServerEnableSecurityHeaders
        | Builtin::HttpServerStop
        | Builtin::CryptoSha256
        | Builtin::CryptoHashPassword
        | Builtin::LogSetLevel
        | Builtin::LogSetFormat
        | Builtin::DtFormatIso
        | Builtin::DtParseIso
        | Builtin::DtParts
        | Builtin::PathNormalize
        | Builtin::PathBasename
        | Builtin::PathDirname
        | Builtin::PathExtension
        | Builtin::PathStem
        | Builtin::PathIsAbs
        | Builtin::PathResolve
        | Builtin::PathExists
        | Builtin::PathIsFile
        | Builtin::PathIsDir
        | Builtin::ColUnique
        | Builtin::ColReverse
        | Builtin::ColFlatten
        | Builtin::ColCounter
        | Builtin::TestFail => Arity::Exact(1),
        Builtin::Push
        | Builtin::Remove
        | Builtin::Split
        | Builtin::Join
        | Builtin::WriteFile
        | Builtin::IsInstance
        | Builtin::DbMigrate
        | Builtin::DbSetBusyTimeout
        | Builtin::HttpServerNotFound
        | Builtin::HttpServerUse
        | Builtin::HttpServerAfter
        | Builtin::HttpServerSetMaxBodySize
        | Builtin::HttpServerSetTimeout
        | Builtin::HttpServerSetMaxConcurrent
        | Builtin::CryptoHmacSha256
        | Builtin::CryptoVerifyPassword
        | Builtin::CryptoJwtVerify
        | Builtin::CryptoConstantTimeEq
        | Builtin::DtAddSeconds
        | Builtin::DtDiffSeconds
        | Builtin::ColChunk
        | Builtin::ColZip
        | Builtin::ColMerge
        | Builtin::ColSetUnion
        | Builtin::ColSetIntersect
        | Builtin::ColSetDiff => Arity::Exact(2),
        Builtin::Replace
        | Builtin::HttpServerGet
        | Builtin::HttpServerPost
        | Builtin::HttpServerPut
        | Builtin::HttpServerPatch
        | Builtin::HttpServerDelete => Arity::Exact(3),
        Builtin::HttpServerRoute => Arity::Exact(4),
        Builtin::HttpServerEnableCors
        | Builtin::HttpClientGet
        | Builtin::HttpClientDelete
        | Builtin::LogDebug
        | Builtin::LogInfo
        | Builtin::LogWarn
        | Builtin::LogError
        | Builtin::ColSort
        | Builtin::TestAssert => Arity::Range(1, 2),
        Builtin::Slice
        | Builtin::HttpServe
        | Builtin::DbExecute
        | Builtin::DbQuery
        | Builtin::DbQueryOne
        | Builtin::DbScalar
        | Builtin::HttpResponse
        | Builtin::HttpClientPost
        | Builtin::HttpClientPut
        | Builtin::HttpClientPatch
        | Builtin::HttpServerStart
        | Builtin::CryptoJwtSign
        | Builtin::TestAssertEq
        | Builtin::TestAssertNe
        | Builtin::TestAssertContains => Arity::Range(2, 3),
        Builtin::HttpClientRequest => Arity::Range(2, 4),
        Builtin::DtFromParts => Arity::Range(3, 6),
        Builtin::Range | Builtin::HttpJson | Builtin::HttpText | Builtin::HttpHtml => {
            Arity::Range(1, 3)
        }
        Builtin::Input | Builtin::CryptoRandomHex | Builtin::EnvLoad => Arity::Range(0, 1),
        Builtin::Min | Builtin::Max | Builtin::PathJoin => Arity::AtLeast(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn check(source: &str) -> Result<(), Vec<SemanticError>> {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        let program = Parser::new(tokens).parse().expect("parse failed");
        SemanticAnalyzer::new().analyze(&program)
    }

    #[test]
    fn accepts_valid_scopes_recursion_and_builtins() {
        let src = "\
let x = 10
fn even(n):
    if n == 0:
        return true
    return odd(n - 1)
fn odd(n):
    if n == 0:
        return false
    return even(n - 1)
print(even(4))
print(len(range(1, 5)))
let f = fn(a, b): a + b
print(f(x, 2))
";
        assert!(check(src).is_ok());
    }

    #[test]
    fn catches_undefined_reads_and_assignments() {
        let errs = check("print(missing)\nnope = 5\nlet a = a + 1\n").unwrap_err();
        assert_eq!(errs.len(), 3);
        assert!(errs[0].message.contains("Undefined variable 'missing'"));
        assert!(errs[1]
            .message
            .contains("Cannot assign to undefined variable 'nope'"));
        assert!(errs[2].message.contains("Undefined variable 'a'"));
    }

    #[test]
    fn catches_invalid_return_break_and_continue_including_inside_nested_fn() {
        let errs = check(
            "\
return 1
break
continue
while true:
    fn inner():
        break
",
        )
        .unwrap_err();
        assert_eq!(errs.len(), 4);
        assert!(errs[0].message.contains("'return'"));
        assert!(errs[1].message.contains("'break'"));
        assert!(errs[2].message.contains("'continue'"));
        assert!(errs[3].message.contains("'break'"));
    }

    #[test]
    fn catches_static_arity_mismatches_without_false_positives_on_reassignment() {
        let errs = check(
            "\
fn add(a, b):
    return a + b
add(1)
len()
range(1, 2, 3, 4)
",
        )
        .unwrap_err();
        assert_eq!(errs.len(), 3);
        assert!(errs[0].message.contains("expects 2 argument(s), got 1"));
        assert!(errs[1].message.contains("expects 1 argument(s), got 0"));
        assert!(errs[2]
            .message
            .contains("expects 1 to 3 argument(s), got 4"));

        // Dynamic rebinding clears static arity so valid dynamic code still passes.
        let dynamic_ok = "\
fn f(a):
    return a
f = fn(a, b): a + b
print(f(1, 2))
";
        assert!(check(dynamic_ok).is_ok());
    }
}
