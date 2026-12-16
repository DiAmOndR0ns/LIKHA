use crate::ast::{
    BinaryOp, Expr, ExprKind, Literal, LogicalOp, MethodDecl, Program, Stmt, StmtKind, UnaryOp,
};
use crate::token::{Token, TokenKind};

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[line {}, column {}] {}",
            self.line, self.column, self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Precedence {
    None = 0,
    Or = 1,         // or
    And = 2,        // and
    Equality = 3,   // == !=
    Comparison = 4, // < <= > >=
    Term = 5,       // + -
    Factor = 6,     // * / %
    Unary = 7,      // ! -
    Call = 8,       // fn(...) target[...]
}

/// Maximum expression nesting depth allowed by the parser to prevent stack overflow.
pub const MAX_EXPR_DEPTH: usize = 64;
/// Maximum indented block nesting depth allowed by the parser to prevent stack overflow.
pub const MAX_BLOCK_DEPTH: usize = 64;
const MAX_PARSE_ERRORS: usize = 100;

pub struct Parser {
    tokens: Vec<Token>,
    current: usize,
    errors: Vec<ParseError>,
    expr_depth: usize,
    block_depth: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            current: 0,
            errors: Vec::new(),
            expr_depth: 0,
            block_depth: 0,
        }
    }

    pub fn parse(mut self) -> Result<Program, Vec<ParseError>> {
        let mut statements = Vec::new();
        self.skip_newlines();

        while !self.is_at_end() && self.errors.len() < MAX_PARSE_ERRORS {
            let before = self.current;
            match self.parse_statement() {
                Ok(stmt) => statements.push(stmt),
                Err(error) => {
                    self.errors.push(error);
                    self.synchronize(false);
                }
            }
            self.skip_newlines();
            if self.current == before && !self.is_at_end() {
                self.advance();
            }
        }

        if self.errors.is_empty() {
            Ok(Program { statements })
        } else {
            Err(self.errors)
        }
    }

    fn parse_statement(&mut self) -> Result<Stmt, ParseError> {
        let token = self.peek().clone();
        match &token.kind {
            TokenKind::Let => self.parse_let_statement(),
            TokenKind::Print => self.parse_print_statement(),
            TokenKind::If => self.parse_if_statement(),
            TokenKind::While => self.parse_while_statement(),
            TokenKind::For => self.parse_for_statement(),
            TokenKind::Try => self.parse_try_catch_statement(),
            TokenKind::Import => self.parse_import_statement(),
            TokenKind::Fn if matches!(self.peek_next_kind(), Some(TokenKind::LeftParen)) => {
                self.parse_expression_statement()
            }
            TokenKind::Fn => self.parse_fn_declaration(),
            TokenKind::Class => self.parse_class_declaration(),
            TokenKind::Return => self.parse_return_statement(),
            TokenKind::Break => self.parse_break_statement(),
            TokenKind::Continue => self.parse_continue_statement(),
            TokenKind::Elif => {
                Err(self.error_at(&token, "Unexpected 'elif' without a matching 'if'."))
            }
            TokenKind::Else => {
                Err(self.error_at(&token, "Unexpected 'else' without a matching 'if'."))
            }
            TokenKind::Catch => {
                Err(self.error_at(&token, "Unexpected 'catch' without a matching 'try'."))
            }
            TokenKind::Identifier(_) if matches!(self.peek_next_kind(), Some(TokenKind::Equal)) => {
                self.parse_assign_statement()
            }
            TokenKind::Identifier(_)
                if self.peek_next_kind().and_then(compound_assign_op).is_some() =>
            {
                self.parse_compound_assign_statement()
            }
            _ => self.parse_expression_statement(),
        }
    }

    fn parse_let_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        if self.check(&TokenKind::LeftParen) {
            let names = self.parse_destructure_names()?;
            self.expect(
                &TokenKind::Equal,
                "Expected '=' after destructuring pattern.",
            )?;
            let value = self.parse_expression(Precedence::None)?;
            self.expect_statement_end("Expected newline after variable declaration.")?;
            return Ok(Stmt::new(
                StmtKind::LetDestructure { names, value },
                kw.line,
                kw.column,
            ));
        }
        let name = self.expect_identifier("Expected variable name after 'let'.")?;
        self.expect(&TokenKind::Equal, "Expected '=' after variable name.")?;
        let value = self.parse_expression(Precedence::None)?;
        self.expect_statement_end("Expected newline after variable declaration.")?;
        Ok(Stmt::new(StmtKind::Let { name, value }, kw.line, kw.column))
    }

    fn parse_destructure_names(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect(
            &TokenKind::LeftParen,
            "Expected '(' to start destructuring pattern.",
        )?;
        let mut names = Vec::new();
        if self.check(&TokenKind::RightParen) {
            let tok = self.peek().clone();
            return Err(self.error_at(
                &tok,
                "Destructuring pattern must contain at least one variable.",
            ));
        }
        loop {
            let name_tok = self.peek().clone();
            let name =
                self.expect_identifier("Expected variable name in destructuring pattern.")?;
            if names.contains(&name) {
                return Err(self.error_at(
                    &name_tok,
                    &format!(
                        "Duplicate variable name '{}' in destructuring pattern.",
                        name
                    ),
                ));
            }
            names.push(name);
            if self.check(&TokenKind::Comma) {
                self.advance();
                if self.check(&TokenKind::RightParen) {
                    break;
                }
            } else {
                break;
            }
        }
        self.expect(
            &TokenKind::RightParen,
            "Expected ')' after destructuring pattern.",
        )?;
        Ok(names)
    }

    fn parse_assign_statement(&mut self) -> Result<Stmt, ParseError> {
        let ident_token = self.advance().clone();
        let name = match ident_token.kind {
            TokenKind::Identifier(name) => name,
            _ => unreachable!("checked identifier before calling parse_assign_statement"),
        };
        self.expect(&TokenKind::Equal, "Expected '=' in assignment.")?;
        let value = self.parse_expression(Precedence::None)?;
        self.expect_statement_end("Expected newline after assignment.")?;
        Ok(Stmt::new(
            StmtKind::Assign { name, value },
            ident_token.line,
            ident_token.column,
        ))
    }

    fn parse_compound_assign_statement(&mut self) -> Result<Stmt, ParseError> {
        let ident_token = self.advance().clone();
        let name = match ident_token.kind {
            TokenKind::Identifier(name) => name,
            _ => unreachable!("checked identifier before calling parse_compound_assign_statement"),
        };
        let op_token = self.advance().clone();
        let op = compound_assign_op(&op_token.kind)
            .expect("checked compound assignment operator before calling");
        let value = self.parse_expression(Precedence::None)?;
        self.expect_statement_end("Expected newline after compound assignment.")?;
        Ok(Stmt::new(
            StmtKind::CompoundAssign { name, op, value },
            ident_token.line,
            ident_token.column,
        ))
    }

    fn parse_print_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        self.expect(&TokenKind::LeftParen, "Expected '(' after 'print'.")?;
        let value = self.parse_expression(Precedence::None)?;
        self.expect(&TokenKind::RightParen, "Expected ')' after print argument.")?;
        self.expect_statement_end("Expected newline after print statement.")?;
        Ok(Stmt::new(StmtKind::Print { value }, kw.line, kw.column))
    }

    fn parse_if_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        self.parse_if_clause(kw.line, kw.column)
    }

    fn parse_if_clause(&mut self, line: usize, column: usize) -> Result<Stmt, ParseError> {
        let condition = self.parse_expression(Precedence::None)?;
        let then_branch = self.parse_block()?;

        let else_branch = if self.check(&TokenKind::Elif) {
            let elif_kw = self.advance().clone();
            let nested_if = self.parse_if_clause(elif_kw.line, elif_kw.column)?;
            Some(vec![nested_if])
        } else if self.check(&TokenKind::Else) {
            self.advance();
            Some(self.parse_block()?)
        } else {
            None
        };

        Ok(Stmt::new(
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            },
            line,
            column,
        ))
    }

    fn parse_while_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let condition = self.parse_expression(Precedence::None)?;
        let body = self.parse_block()?;
        Ok(Stmt::new(
            StmtKind::While { condition, body },
            kw.line,
            kw.column,
        ))
    }

    fn parse_for_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        if self.check(&TokenKind::LeftParen) {
            let vars = self.parse_destructure_names()?;
            self.expect(&TokenKind::In, "Expected 'in' after loop variables.")?;
            let iterable = self.parse_expression(Precedence::None)?;
            let body = self.parse_block()?;
            return Ok(Stmt::new(
                StmtKind::ForDestructure {
                    vars,
                    iterable,
                    body,
                },
                kw.line,
                kw.column,
            ));
        }
        let var = self.expect_identifier("Expected loop variable name after 'for'.")?;
        self.expect(&TokenKind::In, "Expected 'in' after loop variable.")?;
        let iterable = self.parse_expression(Precedence::None)?;
        let body = self.parse_block()?;
        Ok(Stmt::new(
            StmtKind::For {
                var,
                iterable,
                body,
            },
            kw.line,
            kw.column,
        ))
    }

    fn parse_return_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let value = if self.check(&TokenKind::Newline)
            || self.is_at_end()
            || self.check(&TokenKind::Dedent)
        {
            None
        } else {
            Some(self.parse_expression(Precedence::None)?)
        };
        self.expect_statement_end("Expected newline after return statement.")?;
        Ok(Stmt::new(StmtKind::Return { value }, kw.line, kw.column))
    }

    fn parse_break_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        self.expect_statement_end("Expected newline after 'break'.")?;
        Ok(Stmt::new(StmtKind::Break, kw.line, kw.column))
    }

    fn parse_continue_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        self.expect_statement_end("Expected newline after 'continue'.")?;
        Ok(Stmt::new(StmtKind::Continue, kw.line, kw.column))
    }

    fn parse_try_catch_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let try_body = self.parse_block()?;
        self.expect(&TokenKind::Catch, "Expected 'catch' after 'try' block.")?;
        let error_var = match &self.peek().kind {
            TokenKind::Identifier(name) => {
                let name = name.clone();
                self.advance();
                Some(name)
            }
            _ => None,
        };
        let catch_body = self.parse_block()?;
        Ok(Stmt::new(
            StmtKind::TryCatch {
                try_body,
                error_var,
                catch_body,
            },
            kw.line,
            kw.column,
        ))
    }

    fn parse_import_statement(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let target_token = self.peek().clone();
        let (path, is_native) = match target_token.kind {
            TokenKind::String(p) => {
                self.advance();
                (p, false)
            }
            TokenKind::Identifier(name) => {
                self.advance();
                (name, true)
            }
            _ => {
                return Err(self.error_at(
                    &target_token,
                    "Expected module name or string path after 'import' (e.g. import database or import \"utils.src\").",
                ))
            }
        };
        let alias = if self.check(&TokenKind::As) {
            self.advance();
            Some(self.expect_identifier("Expected module alias identifier after 'as'.")?)
        } else if is_native {
            Some(path.clone())
        } else {
            None
        };
        self.expect_statement_end("Expected newline after import statement.")?;
        Ok(Stmt::new(
            StmtKind::Import {
                path,
                alias,
                is_native,
            },
            kw.line,
            kw.column,
        ))
    }

    fn parse_fn_declaration(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let name = self.expect_identifier("Expected function name after 'fn'.")?;
        self.expect(&TokenKind::LeftParen, "Expected '(' after function name.")?;

        let mut params = Vec::new();
        if !self.check(&TokenKind::RightParen) {
            loop {
                let param_token = self.peek().clone();
                let param = self.expect_identifier("Expected parameter name.")?;
                if params.contains(&param) {
                    return Err(self.error_at(
                        &param_token,
                        &format!("Duplicate parameter name '{}'.", param),
                    ));
                }
                params.push(param);

                if self.check(&TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        self.expect(&TokenKind::RightParen, "Expected ')' after parameters.")?;
        let body = self.parse_block()?;

        Ok(Stmt::new(
            StmtKind::FnDecl { name, params, body },
            kw.line,
            kw.column,
        ))
    }

    fn parse_class_declaration(&mut self) -> Result<Stmt, ParseError> {
        let kw = self.advance().clone();
        let name = self.expect_identifier("Expected class name after 'class'.")?;

        let superclass = if self.check(&TokenKind::LeftParen) {
            self.advance();
            let parent = self.expect_identifier("Expected superclass name inside '(...)'.")?;
            self.expect(
                &TokenKind::RightParen,
                "Expected ')' after superclass name.",
            )?;
            Some(parent)
        } else {
            None
        };

        self.expect(&TokenKind::Colon, "Expected ':' after class header.")?;
        self.expect(&TokenKind::Newline, "Expected newline after ':'.")?;
        let indent_token = self.expect(&TokenKind::Indent, "Expected an indented class body.")?;

        let mut methods = Vec::new();
        let errors_before = self.errors.len();
        self.skip_newlines();

        while !self.check(&TokenKind::Dedent) && !self.is_at_end() {
            if !self.check(&TokenKind::Fn) {
                let bad = self.peek().clone();
                self.errors.push(self.error_at(
                    &bad,
                    "Expected method declaration ('fn ...') inside class body.",
                ));
                self.synchronize(true);
                self.skip_newlines();
                continue;
            }
            match self.parse_fn_declaration() {
                Ok(stmt) => {
                    if let StmtKind::FnDecl { name, params, body } = stmt.kind {
                        methods.push(MethodDecl {
                            name,
                            params,
                            body,
                            line: stmt.line,
                            column: stmt.column,
                        });
                    }
                }
                Err(error) => {
                    self.errors.push(error);
                    self.synchronize(true);
                }
            }
            self.skip_newlines();
        }

        self.expect(&TokenKind::Dedent, "Expected end of class body.")?;

        if methods.is_empty() && self.errors.len() == errors_before {
            return Err(self.error_at(
                &indent_token,
                "Expected at least one method inside class body.",
            ));
        }

        Ok(Stmt::new(
            StmtKind::ClassDecl {
                name,
                superclass,
                methods,
            },
            kw.line,
            kw.column,
        ))
    }

    fn parse_expression_statement(&mut self) -> Result<Stmt, ParseError> {
        let expr = self.parse_expression(Precedence::None)?;
        if self.check(&TokenKind::Equal) {
            let eq = self.peek().clone();
            match expr.kind {
                ExprKind::Index { target, index } => {
                    self.advance();
                    let value = self.parse_expression(Precedence::None)?;
                    self.expect_statement_end("Expected newline after index assignment.")?;
                    return Ok(Stmt::new(
                        StmtKind::IndexAssign {
                            target: *target,
                            index: *index,
                            value,
                        },
                        expr.line,
                        expr.column,
                    ));
                }
                ExprKind::GetProp { object, name } => {
                    self.advance();
                    let value = self.parse_expression(Precedence::None)?;
                    self.expect_statement_end("Expected newline after property assignment.")?;
                    return Ok(Stmt::new(
                        StmtKind::PropAssign {
                            object: *object,
                            name,
                            value,
                        },
                        expr.line,
                        expr.column,
                    ));
                }
                _ => return Err(self.error_at(&eq, "Invalid assignment target.")),
            }
        }
        if let Some(op) = compound_assign_op(&self.peek().kind) {
            let op_token = self.peek().clone();
            match expr.kind {
                ExprKind::Index { target, index } => {
                    self.advance();
                    let value = self.parse_expression(Precedence::None)?;
                    self.expect_statement_end("Expected newline after compound index assignment.")?;
                    return Ok(Stmt::new(
                        StmtKind::IndexCompoundAssign {
                            target: *target,
                            index: *index,
                            op,
                            value,
                        },
                        expr.line,
                        expr.column,
                    ));
                }
                ExprKind::GetProp { object, name } => {
                    self.advance();
                    let value = self.parse_expression(Precedence::None)?;
                    self.expect_statement_end(
                        "Expected newline after compound property assignment.",
                    )?;
                    return Ok(Stmt::new(
                        StmtKind::PropCompoundAssign {
                            object: *object,
                            name,
                            op,
                            value,
                        },
                        expr.line,
                        expr.column,
                    ));
                }
                _ => return Err(self.error_at(&op_token, "Invalid compound assignment target.")),
            }
        }
        self.expect_statement_end("Expected newline after expression.")?;
        let (line, column) = (expr.line, expr.column);
        Ok(Stmt::new(StmtKind::Expr(expr), line, column))
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        let colon = self.expect(&TokenKind::Colon, "Expected ':' before block.")?;
        if self.block_depth >= MAX_BLOCK_DEPTH {
            return Err(self.error_at(
                &colon,
                &format!(
                    "Maximum block nesting depth ({}) exceeded.",
                    MAX_BLOCK_DEPTH
                ),
            ));
        }
        self.expect(&TokenKind::Newline, "Expected newline after ':'.")?;
        let indent_token = self.expect(&TokenKind::Indent, "Expected an indented block.")?;

        self.block_depth += 1;
        let result = self.parse_block_body(&indent_token);
        self.block_depth -= 1;
        result
    }

    fn parse_block_body(&mut self, indent_token: &Token) -> Result<Vec<Stmt>, ParseError> {
        let mut statements = Vec::new();
        let errors_before = self.errors.len();
        self.skip_newlines();

        while !self.check(&TokenKind::Dedent)
            && !self.is_at_end()
            && self.errors.len() < MAX_PARSE_ERRORS
        {
            let before = self.current;
            match self.parse_statement() {
                Ok(stmt) => statements.push(stmt),
                Err(error) => {
                    self.errors.push(error);
                    self.synchronize(true);
                }
            }
            self.skip_newlines();
            if self.current == before && !self.check(&TokenKind::Dedent) && !self.is_at_end() {
                self.advance();
            }
        }

        self.expect(&TokenKind::Dedent, "Expected end of indented block.")?;

        if statements.is_empty() && self.errors.len() == errors_before {
            return Err(self.error_at(
                indent_token,
                "Expected at least one statement inside block.",
            ));
        }

        Ok(statements)
    }

    // --- Pratt expression parser ---

    fn parse_expression(&mut self, min_precedence: Precedence) -> Result<Expr, ParseError> {
        if self.expr_depth >= MAX_EXPR_DEPTH {
            let token = self.peek().clone();
            return Err(self.error_at(
                &token,
                &format!(
                    "Maximum expression nesting depth ({}) exceeded.",
                    MAX_EXPR_DEPTH
                ),
            ));
        }
        self.expr_depth += 1;
        let result = self.parse_expression_inner(min_precedence);
        self.expr_depth -= 1;
        result
    }

    fn parse_expression_inner(&mut self, min_precedence: Precedence) -> Result<Expr, ParseError> {
        let mut left = self.parse_prefix()?;

        while self.current_precedence() > min_precedence {
            left = self.parse_infix(left)?;
        }

        Ok(left)
    }

    fn parse_prefix(&mut self) -> Result<Expr, ParseError> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Number(n) => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Literal(Literal::Number(n)),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::String(s) => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Literal(Literal::String(s)),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Literal(Literal::Bool(true)),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Literal(Literal::Bool(false)),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Literal(Literal::Null),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::Identifier(name) => {
                self.advance();
                Ok(Expr::new(
                    ExprKind::Identifier(name),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::Super => {
                self.advance();
                self.expect(&TokenKind::Dot, "Expected '.' after 'super'.")?;
                let method =
                    self.expect_identifier("Expected superclass method name after 'super.'.")?;
                Ok(Expr::new(
                    ExprKind::SuperProp { method },
                    token.line,
                    token.column,
                ))
            }
            TokenKind::Minus => {
                self.advance();
                let right = self.parse_expression(Precedence::Unary)?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Negate,
                        right: Box::new(right),
                    },
                    token.line,
                    token.column,
                ))
            }
            TokenKind::Bang => {
                self.advance();
                let right = self.parse_expression(Precedence::Unary)?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        right: Box::new(right),
                    },
                    token.line,
                    token.column,
                ))
            }
            TokenKind::LeftParen => {
                self.advance();
                if self.check(&TokenKind::RightParen) {
                    self.advance();
                    return Ok(Expr::new(
                        ExprKind::Tuple(Vec::new()),
                        token.line,
                        token.column,
                    ));
                }
                let first = self.parse_expression(Precedence::None)?;
                if self.check(&TokenKind::Comma) {
                    self.advance();
                    let mut elements = vec![first];
                    if !self.check(&TokenKind::RightParen) {
                        loop {
                            elements.push(self.parse_expression(Precedence::None)?);
                            if self.check(&TokenKind::Comma) {
                                self.advance();
                                if self.check(&TokenKind::RightParen) {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RightParen, "Expected ')' after tuple elements.")?;
                    Ok(Expr::new(
                        ExprKind::Tuple(elements),
                        token.line,
                        token.column,
                    ))
                } else {
                    self.expect(&TokenKind::RightParen, "Expected ')' after expression.")?;
                    Ok(first)
                }
            }
            TokenKind::LeftBracket => {
                self.advance();
                let mut elements = Vec::new();
                if !self.check(&TokenKind::RightBracket) {
                    loop {
                        elements.push(self.parse_expression(Precedence::None)?);
                        if self.check(&TokenKind::Comma) {
                            self.advance();
                            if self.check(&TokenKind::RightBracket) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(
                    &TokenKind::RightBracket,
                    "Expected ']' after list elements.",
                )?;
                Ok(Expr::new(
                    ExprKind::List(elements),
                    token.line,
                    token.column,
                ))
            }
            TokenKind::LeftBrace => {
                self.advance();
                let mut entries = Vec::new();
                if !self.check(&TokenKind::RightBrace) {
                    loop {
                        let key = self.parse_expression(Precedence::None)?;
                        self.expect(&TokenKind::Colon, "Expected ':' after dictionary key.")?;
                        let value = self.parse_expression(Precedence::None)?;
                        entries.push((key, value));
                        if self.check(&TokenKind::Comma) {
                            self.advance();
                            if self.check(&TokenKind::RightBrace) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(
                    &TokenKind::RightBrace,
                    "Expected '}' after dictionary entries.",
                )?;
                Ok(Expr::new(ExprKind::Dict(entries), token.line, token.column))
            }
            TokenKind::Fn => {
                self.advance();
                self.expect(&TokenKind::LeftParen, "Expected '(' after 'fn' in lambda.")?;
                let mut params = Vec::new();
                if !self.check(&TokenKind::RightParen) {
                    loop {
                        let param_token = self.peek().clone();
                        let param = self.expect_identifier("Expected lambda parameter name.")?;
                        if params.contains(&param) {
                            return Err(self.error_at(
                                &param_token,
                                &format!("Duplicate parameter name '{}'.", param),
                            ));
                        }
                        params.push(param);
                        if self.check(&TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(
                    &TokenKind::RightParen,
                    "Expected ')' after lambda parameters.",
                )?;
                self.expect(
                    &TokenKind::Colon,
                    "Expected ':' before lambda body expression.",
                )?;
                let body = self.parse_expression(Precedence::None)?;
                Ok(Expr::new(
                    ExprKind::Lambda {
                        params,
                        body: Box::new(body),
                    },
                    token.line,
                    token.column,
                ))
            }
            _ => Err(self.error_at(
                &token,
                &format!("Expected expression, found {:?}.", token.kind),
            )),
        }
    }

    fn parse_infix(&mut self, left: Expr) -> Result<Expr, ParseError> {
        let token = self.peek().clone();

        if token.kind == TokenKind::LeftParen {
            self.advance();
            let mut args = Vec::new();
            if !self.check(&TokenKind::RightParen) {
                loop {
                    args.push(self.parse_expression(Precedence::None)?);
                    if self.check(&TokenKind::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RightParen, "Expected ')' after arguments.")?;
            let (line, column) = (left.line, left.column);
            return Ok(Expr::new(
                ExprKind::Call {
                    callee: Box::new(left),
                    args,
                },
                line,
                column,
            ));
        }

        if token.kind == TokenKind::LeftBracket {
            self.advance();
            let index = self.parse_expression(Precedence::None)?;
            self.expect(&TokenKind::RightBracket, "Expected ']' after index.")?;
            return Ok(Expr::new(
                ExprKind::Index {
                    target: Box::new(left),
                    index: Box::new(index),
                },
                token.line,
                token.column,
            ));
        }

        if token.kind == TokenKind::Dot {
            self.advance();
            let name = self.expect_identifier("Expected property name after '.'.")?;
            return Ok(Expr::new(
                ExprKind::GetProp {
                    object: Box::new(left),
                    name,
                },
                token.line,
                token.column,
            ));
        }

        if matches!(token.kind, TokenKind::And | TokenKind::Or) {
            let (op, prec) = match token.kind {
                TokenKind::And => (LogicalOp::And, Precedence::And),
                TokenKind::Or => (LogicalOp::Or, Precedence::Or),
                _ => unreachable!(),
            };
            self.advance();
            let right = self.parse_expression(prec)?;
            return Ok(Expr::new(
                ExprKind::Logical {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                token.line,
                token.column,
            ));
        }

        let (op, prec) = match token.kind {
            TokenKind::Plus => (BinaryOp::Add, Precedence::Term),
            TokenKind::Minus => (BinaryOp::Sub, Precedence::Term),
            TokenKind::Star => (BinaryOp::Mul, Precedence::Factor),
            TokenKind::Slash => (BinaryOp::Div, Precedence::Factor),
            TokenKind::Percent => (BinaryOp::Mod, Precedence::Factor),
            TokenKind::EqualEqual => (BinaryOp::EqualEqual, Precedence::Equality),
            TokenKind::BangEqual => (BinaryOp::BangEqual, Precedence::Equality),
            TokenKind::Less => (BinaryOp::Less, Precedence::Comparison),
            TokenKind::LessEqual => (BinaryOp::LessEqual, Precedence::Comparison),
            TokenKind::Greater => (BinaryOp::Greater, Precedence::Comparison),
            TokenKind::GreaterEqual => (BinaryOp::GreaterEqual, Precedence::Comparison),
            TokenKind::In => (BinaryOp::In, Precedence::Comparison),
            _ => {
                return Err(self.error_at(
                    &token,
                    &format!("Unexpected token {:?} in expression.", token.kind),
                ))
            }
        };

        self.advance();
        let right = self.parse_expression(prec)?;
        Ok(Expr::new(
            ExprKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
            token.line,
            token.column,
        ))
    }

    fn current_precedence(&self) -> Precedence {
        match self.peek().kind {
            TokenKind::Or => Precedence::Or,
            TokenKind::And => Precedence::And,
            TokenKind::EqualEqual | TokenKind::BangEqual => Precedence::Equality,
            TokenKind::Less
            | TokenKind::LessEqual
            | TokenKind::Greater
            | TokenKind::GreaterEqual
            | TokenKind::In => Precedence::Comparison,
            TokenKind::Plus | TokenKind::Minus => Precedence::Term,
            TokenKind::Star | TokenKind::Slash | TokenKind::Percent => Precedence::Factor,
            TokenKind::LeftParen | TokenKind::LeftBracket | TokenKind::Dot => Precedence::Call,
            _ => Precedence::None,
        }
    }

    // --- Token stream helpers ---

    fn skip_newlines(&mut self) {
        while self.check(&TokenKind::Newline) {
            self.advance();
        }
    }

    fn expect_statement_end(&mut self, message: &str) -> Result<(), ParseError> {
        if self.check(&TokenKind::Newline) {
            self.advance();
            Ok(())
        } else if self.is_at_end() || self.check(&TokenKind::Dedent) {
            Ok(())
        } else {
            let token = self.peek().clone();
            Err(self.error_at(&token, message))
        }
    }

    fn expect(&mut self, expected: &TokenKind, message: &str) -> Result<Token, ParseError> {
        if &self.peek().kind == expected {
            Ok(self.advance().clone())
        } else {
            let token = self.peek().clone();
            Err(self.error_at(&token, message))
        }
    }

    fn expect_identifier(&mut self, message: &str) -> Result<String, ParseError> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Identifier(name) => {
                self.advance();
                Ok(name)
            }
            _ => Err(self.error_at(&token, message)),
        }
    }

    fn synchronize(&mut self, stop_at_dedent: bool) {
        if !self.is_at_end() && !(stop_at_dedent && self.check(&TokenKind::Dedent)) {
            if self.check(&TokenKind::Newline) {
                self.advance();
                return;
            }
            self.advance();
        }

        while !self.is_at_end() {
            if stop_at_dedent && self.check(&TokenKind::Dedent) {
                return;
            }
            if self.check(&TokenKind::Newline) {
                self.advance();
                return;
            }
            if matches!(
                self.peek().kind,
                TokenKind::Let
                    | TokenKind::Fn
                    | TokenKind::Class
                    | TokenKind::Return
                    | TokenKind::If
                    | TokenKind::While
                    | TokenKind::For
                    | TokenKind::Try
                    | TokenKind::Import
                    | TokenKind::Break
                    | TokenKind::Continue
                    | TokenKind::Print
            ) {
                return;
            }
            self.advance();
        }
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn advance(&mut self) -> &Token {
        if !self.is_at_end() {
            self.current += 1;
        }
        &self.tokens[self.current - 1]
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.current]
    }

    fn peek_next_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.current + 1).map(|t| &t.kind)
    }

    fn is_at_end(&self) -> bool {
        self.current >= self.tokens.len() || self.peek().kind == TokenKind::Eof
    }

    fn error_at(&self, token: &Token, message: &str) -> ParseError {
        ParseError {
            message: message.to_string(),
            line: token.line,
            column: token.column,
        }
    }
}

fn compound_assign_op(kind: &TokenKind) -> Option<BinaryOp> {
    match kind {
        TokenKind::PlusEqual => Some(BinaryOp::Add),
        TokenKind::MinusEqual => Some(BinaryOp::Sub),
        TokenKind::StarEqual => Some(BinaryOp::Mul),
        TokenKind::SlashEqual => Some(BinaryOp::Div),
        TokenKind::PercentEqual => Some(BinaryOp::Mod),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;

    fn parse(source: &str) -> Program {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        Parser::new(tokens).parse().expect("parse failed")
    }

    fn parse_errors(source: &str) -> Vec<ParseError> {
        let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
        Parser::new(tokens)
            .parse()
            .expect_err("expected parse errors")
    }

    fn parse_single_expr(source: &str) -> Expr {
        let program = parse(source);
        assert_eq!(program.statements.len(), 1);
        match program.statements.into_iter().next().unwrap().kind {
            StmtKind::Expr(expr) => expr,
            other => panic!("expected expression statement, got {:?}", other),
        }
    }

    #[test]
    fn parses_operator_precedence_and_associativity() {
        // 1 + 2 * 3  =>  1 + (2 * 3)
        let expr = parse_single_expr("1 + 2 * 3\n");
        match expr.kind {
            ExprKind::Binary { left, op, right } => {
                assert_eq!(op, BinaryOp::Add);
                assert_eq!(left.kind, ExprKind::Literal(Literal::Number(1.0)));
                match right.kind {
                    ExprKind::Binary { left, op, right } => {
                        assert_eq!(op, BinaryOp::Mul);
                        assert_eq!(left.kind, ExprKind::Literal(Literal::Number(2.0)));
                        assert_eq!(right.kind, ExprKind::Literal(Literal::Number(3.0)));
                    }
                    other => panic!("expected Mul on right, got {:?}", other),
                }
            }
            other => panic!("expected Add, got {:?}", other),
        }

        // 10 - 3 - 2  =>  (10 - 3) - 2
        let left_assoc = parse_single_expr("10 - 3 - 2\n");
        match left_assoc.kind {
            ExprKind::Binary { left, op, right } => {
                assert_eq!(op, BinaryOp::Sub);
                assert_eq!(right.kind, ExprKind::Literal(Literal::Number(2.0)));
                match left.kind {
                    ExprKind::Binary { left, op, right } => {
                        assert_eq!(op, BinaryOp::Sub);
                        assert_eq!(left.kind, ExprKind::Literal(Literal::Number(10.0)));
                        assert_eq!(right.kind, ExprKind::Literal(Literal::Number(3.0)));
                    }
                    other => panic!("expected Sub on left, got {:?}", other),
                }
            }
            other => panic!("expected Sub, got {:?}", other),
        }

        // (1 + 2) * 3
        let grouped = parse_single_expr("(1 + 2) * 3\n");
        match grouped.kind {
            ExprKind::Binary { left, op, right } => {
                assert_eq!(op, BinaryOp::Mul);
                assert_eq!(right.kind, ExprKind::Literal(Literal::Number(3.0)));
                assert!(matches!(
                    left.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        ..
                    }
                ));
            }
            other => panic!("expected Mul, got {:?}", other),
        }

        // 1 + 2 < 4 == true  =>  ((1 + 2) < 4) == true
        let cmp_eq = parse_single_expr("1 + 2 < 4 == true\n");
        match cmp_eq.kind {
            ExprKind::Binary { left, op, right } => {
                assert_eq!(op, BinaryOp::EqualEqual);
                assert_eq!(right.kind, ExprKind::Literal(Literal::Bool(true)));
                assert!(matches!(
                    left.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Less,
                        ..
                    }
                ));
            }
            other => panic!("expected EqualEqual, got {:?}", other),
        }
    }

    #[test]
    fn parses_unary_and_call_precedence() {
        // -a * b  =>  (-a) * b
        let neg_mul = parse_single_expr("-a * b\n");
        match neg_mul.kind {
            ExprKind::Binary { left, op, right } => {
                assert_eq!(op, BinaryOp::Mul);
                assert!(matches!(
                    left.kind,
                    ExprKind::Unary {
                        op: UnaryOp::Negate,
                        ..
                    }
                ));
                assert_eq!(right.kind, ExprKind::Identifier("b".into()));
            }
            other => panic!("expected Mul, got {:?}", other),
        }

        // -foo(1, 2)  =>  -(foo(1, 2))
        let neg_call = parse_single_expr("-foo(1, 2)\n");
        match neg_call.kind {
            ExprKind::Unary { op, right } => {
                assert_eq!(op, UnaryOp::Negate);
                match right.kind {
                    ExprKind::Call { callee, args } => {
                        assert_eq!(callee.kind, ExprKind::Identifier("foo".into()));
                        assert_eq!(args.len(), 2);
                    }
                    other => panic!("expected Call, got {:?}", other),
                }
            }
            other => panic!("expected Unary Negate, got {:?}", other),
        }

        // !!flag and chained call f(1)(2)
        let double_not = parse_single_expr("!!flag\n");
        assert!(matches!(
            double_not.kind,
            ExprKind::Unary {
                op: UnaryOp::Not,
                right,
            } if matches!(right.kind, ExprKind::Unary { op: UnaryOp::Not, .. })
        ));

        let chained = parse_single_expr("f(1)(2)\n");
        match chained.kind {
            ExprKind::Call { callee, args } => {
                assert_eq!(args.len(), 1);
                assert!(matches!(callee.kind, ExprKind::Call { .. }));
            }
            other => panic!("expected chained Call, got {:?}", other),
        }
    }

    #[test]
    fn parses_statements_and_blocks() {
        let src = "\
let x = null
x = 10
print(x)
if x > 5:
    print(true)
else:
    print(false)
while x > 0:
    x = x - 1
fn add(a, b):
    print(a + b)
";
        let program = parse(src);
        assert_eq!(program.statements.len(), 6);
        assert!(matches!(program.statements[0].kind, StmtKind::Let { .. }));
        assert!(matches!(
            program.statements[1].kind,
            StmtKind::Assign { .. }
        ));
        assert!(matches!(program.statements[2].kind, StmtKind::Print { .. }));
        assert!(matches!(
            program.statements[3].kind,
            StmtKind::If {
                else_branch: Some(_),
                ..
            }
        ));
        assert!(matches!(program.statements[4].kind, StmtKind::While { .. }));
        match &program.statements[5].kind {
            StmtKind::FnDecl { name, params, body } => {
                assert_eq!(name, "add");
                assert_eq!(params, &vec!["a".to_string(), "b".to_string()]);
                assert_eq!(body.len(), 1);
            }
            other => panic!("expected FnDecl, got {:?}", other),
        }
    }

    #[test]
    fn reports_syntax_errors_and_recovers() {
        let errs = parse_errors("let x 1\nlet y = 2\nprint(1 2)\n");
        assert_eq!(errs.len(), 2);
        assert!(errs[0].message.contains("Expected '='"));
        assert!(errs[1].message.contains("Expected ')'"));

        let orphan_else = parse_errors("else:\n    print(1)\n");
        assert!(orphan_else
            .iter()
            .any(|e| e.message.contains("Unexpected 'else'")));

        let missing_block = parse_errors("if true:\nprint(1)\n");
        assert!(missing_block
            .iter()
            .any(|e| e.message.contains("indented block")));

        let dup_param = parse_errors("fn bad(a, a):\n    print(a)\n");
        assert!(dup_param
            .iter()
            .any(|e| e.message.contains("Duplicate parameter")));

        let bad_assign = parse_errors("1 = 2\n");
        assert!(bad_assign
            .iter()
            .any(|e| e.message.contains("Invalid assignment target")));
    }
}
