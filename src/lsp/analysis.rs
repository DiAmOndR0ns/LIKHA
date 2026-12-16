use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{Expr, ExprKind, Program, Stmt, StmtKind};
use crate::lexer::Lexer;
use crate::loader::resolve_imports_in_dir;
use crate::package;
use crate::parser::Parser;
use crate::sema::SemanticAnalyzer;

#[derive(Debug, Clone)]
pub struct LspDiagnostic {
    /// 0-based line
    pub line: usize,
    /// 0-based column
    pub character: usize,
    /// 1 = Error, 2 = Warning
    pub severity: u8,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolKind {
    Variable,
    Function,
    Class,
    Method,
    Parameter,
    Module,
}

impl SymbolKind {
    pub fn lsp_completion_kind(&self) -> u8 {
        match self {
            SymbolKind::Variable | SymbolKind::Parameter => 6,
            SymbolKind::Function => 3,
            SymbolKind::Class => 7,
            SymbolKind::Method => 2,
            SymbolKind::Module => 9,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            SymbolKind::Variable => "variable",
            SymbolKind::Function => "function",
            SymbolKind::Class => "class",
            SymbolKind::Method => "method",
            SymbolKind::Parameter => "parameter",
            SymbolKind::Module => "module",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SymbolInfo {
    pub name: String,
    pub kind: SymbolKind,
    pub params: Vec<String>,
    pub detail: String,
    /// Optional inferred native/class type (e.g. `"database"`, `"Database"`, `"http"`, `"HttpServer"`, `"crypto"`, or user class name)
    pub inferred_type: Option<String>,
    /// Target file URI (defaults to current document URI)
    pub uri: String,
    /// 1-based line
    pub line: usize,
    /// 1-based column
    pub column: usize,
}

#[derive(Debug, Clone)]
pub struct ImportTarget {
    pub line: usize,
    pub raw_path: String,
    pub resolved_uri: Option<String>,
    pub alias: Option<String>,
    pub is_native: bool,
}

#[derive(Debug, Clone)]
pub struct DocumentAnalysis {
    pub uri: String,
    pub text: String,
    pub diagnostics: Vec<LspDiagnostic>,
    pub symbols: Vec<SymbolInfo>,
    /// Methods grouped by class name
    pub class_methods: HashMap<String, Vec<SymbolInfo>>,
    /// Imported module exports grouped by alias name
    pub module_exports: HashMap<String, Vec<SymbolInfo>>,
    pub imports: Vec<ImportTarget>,
}

impl DocumentAnalysis {
    pub fn analyze(uri: &str, text: &str) -> Self {
        let mut analysis = Self {
            uri: uri.to_string(),
            text: text.to_string(),
            diagnostics: Vec::new(),
            symbols: Vec::new(),
            class_methods: HashMap::new(),
            module_exports: HashMap::new(),
            imports: Vec::new(),
        };

        let file_path = uri_to_path(uri);
        let base_dir = file_path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        // 1. Lex
        let tokens = match Lexer::new(text).scan_tokens() {
            Ok(toks) => toks,
            Err(lex_errors) => {
                for err in lex_errors {
                    analysis.diagnostics.push(LspDiagnostic {
                        line: err.line.saturating_sub(1),
                        character: err.column.saturating_sub(1),
                        severity: 1,
                        message: err.message,
                    });
                }
                return analysis;
            }
        };

        // 2. Parse
        let program = match Parser::new(tokens).parse() {
            Ok(prog) => prog,
            Err(parse_errors) => {
                for err in parse_errors {
                    analysis.diagnostics.push(LspDiagnostic {
                        line: err.line.saturating_sub(1),
                        character: err.column.saturating_sub(1),
                        severity: 1,
                        message: err.message,
                    });
                }
                return analysis;
            }
        };

        // 3. Collect local & imported symbols for completion, hover, definition, and signature help
        analysis.collect_program_symbols(&program, base_dir);

        // 4. Resolve imports + run semantic analysis for real-time diagnostics
        let has_file_imports = program.statements.iter().any(|s| {
            matches!(
                s.kind,
                StmtKind::Import {
                    is_native: false,
                    ..
                }
            )
        });

        match resolve_imports_in_dir(program.clone(), base_dir) {
            Ok(resolved) => {
                let line_count = text.lines().count().max(1);
                if let Err(sema_errors) = SemanticAnalyzer::new().analyze(&resolved) {
                    for err in sema_errors {
                        // When file imports were inlined, only surface diagnostics whose line fits
                        // the active document (import syntax/semantic errors in other files are
                        // reported when those files are opened or via LoadError).
                        if has_file_imports && err.line > line_count {
                            continue;
                        }
                        analysis.diagnostics.push(LspDiagnostic {
                            line: err.line.saturating_sub(1),
                            character: err.column.saturating_sub(1),
                            severity: 1,
                            message: err.message,
                        });
                    }
                }
            }
            Err(load_err) => {
                let (line, col) = extract_line_col_prefix(&load_err.message).unwrap_or((1, 1));
                analysis.diagnostics.push(LspDiagnostic {
                    line: line.saturating_sub(1),
                    character: col.saturating_sub(1),
                    severity: 1,
                    message: load_err.message,
                });
            }
        }

        analysis
    }

    fn collect_program_symbols(&mut self, program: &Program, base_dir: &Path) {
        let mut var_types: HashMap<String, String> = HashMap::new();
        self.collect_stmts(&program.statements, base_dir, &mut var_types);
    }

    fn collect_stmts(
        &mut self,
        stmts: &[Stmt],
        base_dir: &Path,
        var_types: &mut HashMap<String, String>,
    ) {
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::Import {
                    path,
                    alias,
                    is_native,
                } => {
                    if *is_native {
                        let name = alias.clone().unwrap_or_else(|| path.clone());
                        if matches!(
                            path.as_str(),
                            "database"
                                | "http"
                                | "crypto"
                                | "logging"
                                | "datetime"
                                | "path"
                                | "collections"
                                | "testing"
                        ) {
                            var_types.insert(name.clone(), path.clone());
                            self.symbols.push(SymbolInfo {
                                name: name.clone(),
                                kind: SymbolKind::Module,
                                params: Vec::new(),
                                detail: format!("native module '{}'", path),
                                inferred_type: Some(path.clone()),
                                uri: self.uri.clone(),
                                line: stmt.line,
                                column: stmt.column,
                            });
                            self.imports.push(ImportTarget {
                                line: stmt.line,
                                raw_path: path.clone(),
                                resolved_uri: None,
                                alias: Some(name),
                                is_native: true,
                            });
                        } else if let Ok(Some(pkg_entry)) =
                            package::resolve_installed_package_entry(base_dir, path)
                        {
                            let resolved_uri = path_to_uri(&pkg_entry);
                            let exported = load_file_exports(&pkg_entry, &resolved_uri);
                            var_types.insert(name.clone(), format!("module:{}", name));
                            self.symbols.push(SymbolInfo {
                                name: name.clone(),
                                kind: SymbolKind::Module,
                                params: Vec::new(),
                                detail: format!("package '{}'", path),
                                inferred_type: Some(format!("module:{}", name)),
                                uri: resolved_uri.clone(),
                                line: 1,
                                column: 1,
                            });
                            self.module_exports.insert(name.clone(), exported);
                            self.imports.push(ImportTarget {
                                line: stmt.line,
                                raw_path: path.clone(),
                                resolved_uri: Some(resolved_uri),
                                alias: Some(name),
                                is_native: false,
                            });
                        } else {
                            var_types.insert(name.clone(), path.clone());
                            self.symbols.push(SymbolInfo {
                                name: name.clone(),
                                kind: SymbolKind::Module,
                                params: Vec::new(),
                                detail: format!("module '{}'", path),
                                inferred_type: Some(path.clone()),
                                uri: self.uri.clone(),
                                line: stmt.line,
                                column: stmt.column,
                            });
                            self.imports.push(ImportTarget {
                                line: stmt.line,
                                raw_path: path.clone(),
                                resolved_uri: None,
                                alias: Some(name),
                                is_native: true,
                            });
                        }
                    } else {
                        let resolved_path = resolve_rel_path(base_dir, path);
                        let resolved_uri = path_to_uri(&resolved_path);
                        let exported = load_file_exports(&resolved_path, &resolved_uri);
                        if let Some(alias_name) = alias {
                            var_types.insert(alias_name.clone(), format!("module:{}", alias_name));
                            self.symbols.push(SymbolInfo {
                                name: alias_name.clone(),
                                kind: SymbolKind::Module,
                                params: Vec::new(),
                                detail: format!("module \"{}\"", path),
                                inferred_type: Some(format!("module:{}", alias_name)),
                                uri: resolved_uri.clone(),
                                line: 1,
                                column: 1,
                            });
                            self.module_exports.insert(alias_name.clone(), exported);
                        } else {
                            // Unaliased import merges top-level exports into scope
                            for sym in exported {
                                if let Some(ref ty) = sym.inferred_type {
                                    var_types.insert(sym.name.clone(), ty.clone());
                                }
                                self.symbols.push(sym);
                            }
                        }
                        self.imports.push(ImportTarget {
                            line: stmt.line,
                            raw_path: path.clone(),
                            resolved_uri: Some(resolved_uri),
                            alias: alias.clone(),
                            is_native: false,
                        });
                    }
                }
                StmtKind::Let { name, value } => {
                    let inferred = infer_expr_type(
                        value,
                        var_types,
                        &self.class_methods,
                        &self.module_exports,
                    );
                    if let Some(ref ty) = inferred {
                        var_types.insert(name.clone(), ty.clone());
                    }
                    let detail = match &inferred {
                        Some(ty) => format!("let {}: {}", name, ty),
                        None => format!("let {}", name),
                    };
                    self.symbols.push(SymbolInfo {
                        name: name.clone(),
                        kind: SymbolKind::Variable,
                        params: Vec::new(),
                        detail,
                        inferred_type: inferred,
                        uri: self.uri.clone(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                }
                StmtKind::LetDestructure { names, .. } => {
                    for name in names {
                        self.symbols.push(SymbolInfo {
                            name: name.clone(),
                            kind: SymbolKind::Variable,
                            params: Vec::new(),
                            detail: format!("let {}", name),
                            inferred_type: None,
                            uri: self.uri.clone(),
                            line: stmt.line,
                            column: stmt.column,
                        });
                    }
                }
                StmtKind::FnDecl { name, params, body } => {
                    let detail = format!("fn {}({})", name, params.join(", "));
                    self.symbols.push(SymbolInfo {
                        name: name.clone(),
                        kind: SymbolKind::Function,
                        params: params.clone(),
                        detail,
                        inferred_type: None,
                        uri: self.uri.clone(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                    for p in params {
                        self.symbols.push(SymbolInfo {
                            name: p.clone(),
                            kind: SymbolKind::Parameter,
                            params: Vec::new(),
                            detail: format!("parameter {} of {}", p, name),
                            inferred_type: None,
                            uri: self.uri.clone(),
                            line: stmt.line,
                            column: stmt.column,
                        });
                    }
                    self.collect_stmts(body, base_dir, var_types);
                }
                StmtKind::ClassDecl {
                    name,
                    superclass,
                    methods,
                } => {
                    let init_params = methods
                        .iter()
                        .find(|m| m.name == "init")
                        .map(|m| m.params.iter().skip(1).cloned().collect::<Vec<_>>())
                        .unwrap_or_default();
                    let detail = match superclass {
                        Some(parent) => format!("class {}({})", name, parent),
                        None => format!("class {}", name),
                    };
                    self.symbols.push(SymbolInfo {
                        name: name.clone(),
                        kind: SymbolKind::Class,
                        params: init_params,
                        detail,
                        inferred_type: Some(name.clone()),
                        uri: self.uri.clone(),
                        line: stmt.line,
                        column: stmt.column,
                    });

                    let mut m_list = Vec::new();
                    for method in methods {
                        let visible_params: Vec<String> =
                            method.params.iter().skip(1).cloned().collect();
                        m_list.push(SymbolInfo {
                            name: method.name.clone(),
                            kind: SymbolKind::Method,
                            params: visible_params.clone(),
                            detail: format!(
                                "fn {}.{}({})",
                                name,
                                method.name,
                                visible_params.join(", ")
                            ),
                            inferred_type: None,
                            uri: self.uri.clone(),
                            line: method.line,
                            column: method.column,
                        });
                        for p in &method.params {
                            self.symbols.push(SymbolInfo {
                                name: p.clone(),
                                kind: SymbolKind::Parameter,
                                params: Vec::new(),
                                detail: format!("parameter {} of {}.{}", p, name, method.name),
                                inferred_type: if p == "self" {
                                    Some(name.clone())
                                } else {
                                    None
                                },
                                uri: self.uri.clone(),
                                line: method.line,
                                column: method.column,
                            });
                        }
                        self.collect_stmts(&method.body, base_dir, var_types);
                    }
                    self.class_methods.insert(name.clone(), m_list);
                }
                StmtKind::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.collect_stmts(then_branch, base_dir, var_types);
                    if let Some(eb) = else_branch {
                        self.collect_stmts(eb, base_dir, var_types);
                    }
                }
                StmtKind::While { body, .. } => {
                    self.collect_stmts(body, base_dir, var_types);
                }
                StmtKind::For { var, body, .. } => {
                    self.symbols.push(SymbolInfo {
                        name: var.clone(),
                        kind: SymbolKind::Variable,
                        params: Vec::new(),
                        detail: format!("loop variable {}", var),
                        inferred_type: None,
                        uri: self.uri.clone(),
                        line: stmt.line,
                        column: stmt.column,
                    });
                    self.collect_stmts(body, base_dir, var_types);
                }
                StmtKind::ForDestructure { vars, body, .. } => {
                    for var in vars {
                        self.symbols.push(SymbolInfo {
                            name: var.clone(),
                            kind: SymbolKind::Variable,
                            params: Vec::new(),
                            detail: format!("loop variable {}", var),
                            inferred_type: None,
                            uri: self.uri.clone(),
                            line: stmt.line,
                            column: stmt.column,
                        });
                    }
                    self.collect_stmts(body, base_dir, var_types);
                }
                StmtKind::TryCatch {
                    try_body,
                    error_var,
                    catch_body,
                } => {
                    self.collect_stmts(try_body, base_dir, var_types);
                    if let Some(ev) = error_var {
                        self.symbols.push(SymbolInfo {
                            name: ev.clone(),
                            kind: SymbolKind::Variable,
                            params: Vec::new(),
                            detail: format!("catch error {}", ev),
                            inferred_type: Some("String".to_string()),
                            uri: self.uri.clone(),
                            line: stmt.line,
                            column: stmt.column,
                        });
                    }
                    self.collect_stmts(catch_body, base_dir, var_types);
                }
                _ => {}
            }
        }
    }

    pub fn find_symbol(&self, name: &str) -> Option<&SymbolInfo> {
        self.symbols.iter().find(|s| s.name == name)
    }

    pub fn lookup_type_for_ident(&self, ident: &str) -> Option<String> {
        self.symbols
            .iter()
            .rev()
            .find(|s| s.name == ident)
            .and_then(|s| s.inferred_type.clone())
    }
}

fn infer_expr_type(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    class_methods: &HashMap<String, Vec<SymbolInfo>>,
    module_exports: &HashMap<String, Vec<SymbolInfo>>,
) -> Option<String> {
    match &expr.kind {
        ExprKind::Call { callee, .. } => match &callee.kind {
            ExprKind::GetProp { object, name } => {
                if let ExprKind::Identifier(obj_name) = &object.kind {
                    let obj_ty = var_types
                        .get(obj_name)
                        .map(String::as_str)
                        .unwrap_or(obj_name);
                    if obj_ty == "database" && name == "connect" {
                        return Some("Database".to_string());
                    }
                    if obj_ty == "http" && name == "create_server" {
                        return Some("HttpServer".to_string());
                    }
                    if let Some(exports) = module_exports.get(obj_name) {
                        if let Some(sym) = exports.iter().find(|s| s.name == *name) {
                            if sym.kind == SymbolKind::Class {
                                return Some(sym.name.clone());
                            }
                            if sym.name.contains("init_database") {
                                return Some("Database".to_string());
                            }
                        }
                    }
                }
                None
            }
            ExprKind::Identifier(fn_name) => {
                if class_methods.contains_key(fn_name) {
                    Some(fn_name.clone())
                } else {
                    None
                }
            }
            _ => None,
        },
        ExprKind::Identifier(name) => var_types.get(name).cloned(),
        _ => None,
    }
}

fn load_file_exports(path: &Path, uri: &str) -> Vec<SymbolInfo> {
    let Ok(source) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(tokens) = Lexer::new(&source).scan_tokens() else {
        return Vec::new();
    };
    let Ok(program) = Parser::new(tokens).parse() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for stmt in &program.statements {
        match &stmt.kind {
            StmtKind::Let { name, .. } => out.push(SymbolInfo {
                name: name.clone(),
                kind: SymbolKind::Variable,
                params: Vec::new(),
                detail: format!("let {}", name),
                inferred_type: None,
                uri: uri.to_string(),
                line: stmt.line,
                column: stmt.column,
            }),
            StmtKind::FnDecl { name, params, .. } => out.push(SymbolInfo {
                name: name.clone(),
                kind: SymbolKind::Function,
                params: params.clone(),
                detail: format!("fn {}({})", name, params.join(", ")),
                inferred_type: None,
                uri: uri.to_string(),
                line: stmt.line,
                column: stmt.column,
            }),
            StmtKind::ClassDecl {
                name,
                superclass,
                methods,
            } => {
                let init_params = methods
                    .iter()
                    .find(|m| m.name == "init")
                    .map(|m| m.params.iter().skip(1).cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                let detail = match superclass {
                    Some(parent) => format!("class {}({})", name, parent),
                    None => format!("class {}", name),
                };
                out.push(SymbolInfo {
                    name: name.clone(),
                    kind: SymbolKind::Class,
                    params: init_params,
                    detail,
                    inferred_type: Some(name.clone()),
                    uri: uri.to_string(),
                    line: stmt.line,
                    column: stmt.column,
                });
            }
            _ => {}
        }
    }
    out
}

fn resolve_rel_path(base_dir: &Path, raw: &str) -> PathBuf {
    let candidate = base_dir.join(raw);
    if candidate.exists() || Path::new(raw).extension().is_some() {
        candidate
    } else {
        let mut with_ext = candidate;
        with_ext.set_extension("src");
        with_ext
    }
}

fn extract_line_col_prefix(msg: &str) -> Option<(usize, usize)> {
    let rest = msg.strip_prefix("[line ")?;
    let (line_str, after_line) = rest.split_once(", column ")?;
    let (col_str, _) = after_line.split_once(']')?;
    let line = line_str.trim().parse::<usize>().ok()?;
    let col = col_str.trim().parse::<usize>().ok()?;
    Some((line, col))
}

// --- Cursor context helpers (word, member access `obj.prop`, active call signature) ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordContext {
    pub word: String,
    pub receiver: Option<String>,
}

/// Extracts the identifier under `(line, character)` (0-based) and optional `receiver.` prefix.
pub fn word_at_position(text: &str, line: usize, character: usize) -> Option<WordContext> {
    let target_line = text.lines().nth(line)?;
    let chars: Vec<char> = target_line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let pos = character.min(chars.len());

    let mut start = pos;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = pos;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }

    if start == end {
        return None;
    }
    let word: String = chars[start..end].iter().collect();

    // Check if preceded by `<receiver>.`
    let receiver = if start > 0 && chars[start - 1] == '.' {
        let mut r_end = start - 1;
        while r_end > 0 && chars[r_end - 1].is_whitespace() {
            r_end -= 1;
        }
        let mut r_start = r_end;
        while r_start > 0 && is_ident_char(chars[r_start - 1]) {
            r_start -= 1;
        }
        if r_start < r_end {
            Some(chars[r_start..r_end].iter().collect())
        } else {
            None
        }
    } else {
        None
    };

    Some(WordContext { word, receiver })
}

/// Detects if the cursor is right after `<ident>.` (with an optional partial member prefix).
pub fn dot_receiver_at_position(text: &str, line: usize, character: usize) -> Option<String> {
    let target_line = text.lines().nth(line)?;
    let chars: Vec<char> = target_line.chars().collect();
    let mut pos = character.min(chars.len());
    while pos > 0 && is_ident_char(chars[pos - 1]) {
        pos -= 1;
    }
    if pos == 0 || chars[pos - 1] != '.' {
        return None;
    }
    let r_end = pos - 1;
    let mut r_start = r_end;
    while r_start > 0 && is_ident_char(chars[r_start - 1]) {
        r_start -= 1;
    }
    if r_start < r_end {
        Some(chars[r_start..r_end].iter().collect())
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallContext {
    pub receiver: Option<String>,
    pub callee: String,
    pub active_param: usize,
}

/// Finds the innermost unclosed `callee(arg0, arg1, ...` surrounding `(line, character)` (0-based).
pub fn call_context_at_position(text: &str, line: usize, character: usize) -> Option<CallContext> {
    let target_line = text.lines().nth(line)?;
    let chars: Vec<char> = target_line.chars().collect();
    let pos = character.min(chars.len());

    let mut depth = 0i32;
    let mut commas = 0usize;
    let mut in_string: Option<char> = None;

    // Scan left from cursor on the current line to find enclosing `(`
    let mut i = pos;
    let mut open_paren_idx: Option<usize> = None;
    while i > 0 {
        i -= 1;
        let ch = chars[i];
        if let Some(q) = in_string {
            if ch == q {
                in_string = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_string = Some(ch),
            ')' => depth += 1,
            '(' => {
                if depth == 0 {
                    open_paren_idx = Some(i);
                    break;
                }
                depth -= 1;
            }
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }

    let paren_pos = open_paren_idx?;
    let mut c_end = paren_pos;
    while c_end > 0 && chars[c_end - 1].is_whitespace() {
        c_end -= 1;
    }
    let mut c_start = c_end;
    while c_start > 0 && is_ident_char(chars[c_start - 1]) {
        c_start -= 1;
    }
    if c_start == c_end {
        return None;
    }
    let callee: String = chars[c_start..c_end].iter().collect();

    let receiver = if c_start > 0 && chars[c_start - 1] == '.' {
        let r_end = c_start - 1;
        let mut r_start = r_end;
        while r_start > 0 && is_ident_char(chars[r_start - 1]) {
            r_start -= 1;
        }
        if r_start < r_end {
            Some(chars[r_start..r_end].iter().collect())
        } else {
            None
        }
    } else {
        None
    };

    Some(CallContext {
        receiver,
        callee,
        active_param: commas,
    })
}

fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

// --- URI <-> File Path Helpers ---

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    // Windows URIs look like `file:///C:/Users/...` -> strip leading `/` before `C:`
    let cleaned = if decoded.len() >= 3
        && decoded.as_bytes()[0] == b'/'
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        &decoded[1..]
    } else {
        &decoded
    };
    Some(PathBuf::from(cleaned))
}

pub fn path_to_uri(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut raw = canonical.to_string_lossy().replace('\\', "/");
    // Strip Windows extended-length prefix `//?/C:/...`
    if let Some(stripped) = raw.strip_prefix("//?/") {
        raw = stripped.to_string();
    }
    if raw.starts_with('/') {
        format!("file://{}", raw)
    } else {
        format!("file:///{}", raw)
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
