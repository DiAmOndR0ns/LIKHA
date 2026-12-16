use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{Expr, ExprKind, Literal, Program, Stmt, StmtKind};
use crate::diagnostic::{format_lex_error, format_parse_error};
use crate::lexer::Lexer;
use crate::package;
use crate::parser::Parser;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    pub message: String,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

struct LoaderState {
    loaded_global: HashSet<PathBuf>,
    cached_modules: HashMap<PathBuf, String>,
    stack: Vec<PathBuf>,
    next_mod_id: usize,
    hoisted_defs: Vec<Stmt>,
}

impl LoaderState {
    fn new() -> Self {
        Self {
            loaded_global: HashSet::new(),
            cached_modules: HashMap::new(),
            stack: Vec::new(),
            next_mod_id: 0,
            hoisted_defs: Vec::new(),
        }
    }
}

/// Loads, lexes, parses, and resolves all `import "..."` and `import "..." as alias`
/// statements transitively starting from `entry_path`, returning a single linked `Program`.
pub fn load_file_with_imports(entry_path: &Path) -> Result<(String, Program), LoadError> {
    let source = fs::read_to_string(entry_path).map_err(|e| LoadError {
        message: format!("Could not read '{}': {}", entry_path.display(), e),
    })?;
    let program = parse_source(&source, entry_path)?;

    let canonical = canonical_or_owned(entry_path);
    let base_dir = entry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut state = LoaderState::new();
    state.loaded_global.insert(canonical.clone());
    state.stack.push(canonical);

    let mut body_stmts = Vec::new();
    resolve_stmts(program.statements, base_dir, &mut state, &mut body_stmts)?;

    let mut all_stmts = state.hoisted_defs;
    all_stmts.extend(body_stmts);

    Ok((
        source,
        Program {
            statements: all_stmts,
        },
    ))
}

/// Resolves any `import "..."` statements inside an already-parsed `Program` relative to `base_dir`.
pub fn resolve_imports_in_dir(program: Program, base_dir: &Path) -> Result<Program, LoadError> {
    let mut state = LoaderState::new();
    let mut body_stmts = Vec::new();
    resolve_stmts(program.statements, base_dir, &mut state, &mut body_stmts)?;

    let mut all_stmts = state.hoisted_defs;
    all_stmts.extend(body_stmts);
    Ok(Program {
        statements: all_stmts,
    })
}

fn resolve_stmts(
    stmts: Vec<Stmt>,
    base_dir: &Path,
    state: &mut LoaderState,
    out: &mut Vec<Stmt>,
) -> Result<(), LoadError> {
    for stmt in stmts {
        match stmt.kind {
            StmtKind::Import {
                path,
                alias,
                is_native: true,
            } => {
                if is_supported_native_module(&path) {
                    let binding_name = alias.unwrap_or_else(|| path.clone());
                    out.push(Stmt::new(
                        StmtKind::Let {
                            name: binding_name,
                            value: Expr::new(
                                ExprKind::Call {
                                    callee: Box::new(Expr::new(
                                        ExprKind::Identifier("__native_module".to_string()),
                                        stmt.line,
                                        stmt.column,
                                    )),
                                    args: vec![Expr::new(
                                        ExprKind::Literal(Literal::String(path)),
                                        stmt.line,
                                        stmt.column,
                                    )],
                                },
                                stmt.line,
                                stmt.column,
                            ),
                        },
                        stmt.line,
                        stmt.column,
                    ));
                } else {
                    let pkg_entry = package::resolve_installed_package_entry(base_dir, &path)
                        .map_err(|msg| LoadError {
                            message: format!(
                                "[line {}, column {}] {}",
                                stmt.line, stmt.column, msg
                            ),
                        })?;
                    let Some(target_path) = pkg_entry else {
                        return Err(LoadError {
                            message: format!(
                                "[line {}, column {}] Unknown native module '{}' (and no installed package '{}' found). Available native modules: database, http, crypto, logging, datetime, path, collections, testing — or install a package with 'likha add {}'.",
                                stmt.line, stmt.column, path, path, path
                            ),
                        });
                    };
                    let binding_name = alias.unwrap_or_else(|| path.clone());
                    load_isolated_module(
                        &target_path,
                        &path,
                        &binding_name,
                        &path,
                        base_dir,
                        stmt.line,
                        stmt.column,
                        state,
                        out,
                    )?;
                }
            }
            StmtKind::Import {
                path,
                alias: None,
                is_native: false,
            } => {
                let target_path = resolve_module_path(base_dir, &path);
                let canonical = canonical_or_owned(&target_path);

                if state.stack.contains(&canonical) {
                    return Err(LoadError {
                        message: format!(
                            "[line {}, column {}] Circular import detected: '{}'.",
                            stmt.line,
                            stmt.column,
                            target_path.display()
                        ),
                    });
                }

                if state.loaded_global.contains(&canonical) {
                    continue;
                }

                let mod_source = read_module_file(&target_path, &path, stmt.line, stmt.column)?;
                let mod_program = parse_source(&mod_source, &target_path)?;
                let mod_dir = target_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(base_dir);

                state.loaded_global.insert(canonical.clone());
                state.stack.push(canonical);
                resolve_stmts(mod_program.statements, mod_dir, state, out)?;
                state.stack.pop();
            }
            StmtKind::Import {
                path,
                alias: Some(alias),
                is_native: false,
            } => {
                let target_path = resolve_module_path(base_dir, &path);
                let mod_display_name = target_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&alias)
                    .to_string();
                load_isolated_module(
                    &target_path,
                    &path,
                    &alias,
                    &mod_display_name,
                    base_dir,
                    stmt.line,
                    stmt.column,
                    state,
                    out,
                )?;
            }
            _ => out.push(stmt),
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn load_isolated_module(
    target_path: &Path,
    raw_path: &str,
    binding_name: &str,
    display_name: &str,
    fallback_dir: &Path,
    line: usize,
    column: usize,
    state: &mut LoaderState,
    out: &mut Vec<Stmt>,
) -> Result<(), LoadError> {
    let canonical = canonical_or_owned(target_path);

    if state.stack.contains(&canonical) {
        return Err(LoadError {
            message: format!(
                "[line {}, column {}] Circular import detected: '{}'.",
                line,
                column,
                target_path.display()
            ),
        });
    }

    let cache_var = if let Some(existing) = state.cached_modules.get(&canonical) {
        existing.clone()
    } else {
        let mod_source = read_module_file(target_path, raw_path, line, column)?;
        let mod_program = parse_source(&mod_source, target_path).map_err(|err| LoadError {
            message: format!(
                "[line {}, column {}] In imported module '{}': {}",
                line, column, raw_path, err.message
            ),
        })?;
        let mod_dir = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(fallback_dir);

        let mod_id = state.next_mod_id;
        state.next_mod_id += 1;
        let init_fn_name = format!("__likha_mod_init_{}", mod_id);
        let cache_name = format!("__likha_mod_cache_{}", mod_id);

        state.stack.push(canonical.clone());
        let mut mod_body = Vec::new();
        resolve_stmts(mod_program.statements, mod_dir, state, &mut mod_body).map_err(|err| {
            LoadError {
                message: format!(
                    "[line {}, column {}] In imported module '{}': {}",
                    line, column, raw_path, err.message
                ),
            }
        })?;
        state.stack.pop();

        let export_names = collect_export_names(&mod_body);
        let export_pairs: Vec<(String, Expr)> = export_names
            .into_iter()
            .map(|n| {
                let ident = Expr::new(ExprKind::Identifier(n.clone()), line, column);
                (n, ident)
            })
            .collect();

        mod_body.push(Stmt::new(
            StmtKind::Return {
                value: Some(Expr::new(
                    ExprKind::MakeModule {
                        name: display_name.to_string(),
                        exports: export_pairs,
                    },
                    line,
                    column,
                )),
            },
            line,
            column,
        ));

        // Hoist module initializer and cached singleton to top level so every importer
        // shares the exact same initialized Module instance.
        state.hoisted_defs.push(Stmt::new(
            StmtKind::FnDecl {
                name: init_fn_name.clone(),
                params: Vec::new(),
                body: mod_body,
            },
            line,
            column,
        ));
        state.hoisted_defs.push(Stmt::new(
            StmtKind::Let {
                name: cache_name.clone(),
                value: Expr::new(
                    ExprKind::Call {
                        callee: Box::new(Expr::new(
                            ExprKind::Identifier(init_fn_name),
                            line,
                            column,
                        )),
                        args: Vec::new(),
                    },
                    line,
                    column,
                ),
            },
            line,
            column,
        ));

        state.cached_modules.insert(canonical, cache_name.clone());
        cache_name
    };

    out.push(Stmt::new(
        StmtKind::Let {
            name: binding_name.to_string(),
            value: Expr::new(ExprKind::Identifier(cache_var), line, column),
        },
        line,
        column,
    ));
    Ok(())
}

fn collect_export_names(stmts: &[Stmt]) -> Vec<String> {
    let mut names = Vec::new();
    let mut push_unique = |name: &str| {
        if !name.starts_with("__likha_") && !names.iter().any(|existing: &String| existing == name)
        {
            names.push(name.to_string());
        }
    };

    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name, .. } => push_unique(name),
            StmtKind::LetDestructure { names: ns, .. } => {
                for n in ns {
                    push_unique(n);
                }
            }
            StmtKind::FnDecl { name, .. } => push_unique(name),
            StmtKind::ClassDecl { name, .. } => push_unique(name),
            _ => {}
        }
    }
    names
}

fn read_module_file(
    target_path: &Path,
    raw_path: &str,
    line: usize,
    column: usize,
) -> Result<String, LoadError> {
    fs::read_to_string(target_path).map_err(|e| LoadError {
        message: format!(
            "[line {}, column {}] Could not import '{}' (resolved to '{}'): {}",
            line,
            column,
            raw_path,
            target_path.display(),
            e
        ),
    })
}

fn parse_source(source: &str, path: &Path) -> Result<Program, LoadError> {
    let path_str = path.to_string_lossy();
    let tokens = Lexer::new(source).scan_tokens().map_err(|errors| {
        let rendered: Vec<String> = errors
            .iter()
            .map(|e| format_lex_error(source, Some(&path_str), e))
            .collect();
        LoadError {
            message: rendered.join("\n"),
        }
    })?;

    Parser::new(tokens).parse().map_err(|errors| {
        let rendered: Vec<String> = errors
            .iter()
            .map(|e| format_parse_error(source, Some(&path_str), e))
            .collect();
        LoadError {
            message: rendered.join("\n"),
        }
    })
}

fn resolve_module_path(base_dir: &Path, raw: &str) -> PathBuf {
    let candidate = base_dir.join(raw);
    if candidate.exists() || Path::new(raw).extension().is_some() {
        candidate
    } else {
        let mut with_ext = candidate;
        with_ext.set_extension("src");
        with_ext
    }
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_supported_native_module(name: &str) -> bool {
    matches!(
        name,
        "database"
            | "http"
            | "crypto"
            | "logging"
            | "datetime"
            | "path"
            | "collections"
            | "testing"
    )
}
