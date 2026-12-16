use crate::token::{Token, TokenKind};

#[derive(Debug, Clone, PartialEq)]
pub struct LexError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[line {}, column {}] {}",
            self.line, self.column, self.message
        )
    }
}

pub struct Lexer {
    chars: Vec<char>,
    start: usize,
    current: usize,
    line: usize,
    column: usize,
    start_column: usize,
    tokens: Vec<Token>,
    errors: Vec<LexError>,
    indent_stack: Vec<usize>,
    at_line_start: bool,
    open_delimiters: Vec<(char, usize, usize)>,
}

impl Lexer {
    pub fn new(source: &str) -> Self {
        let normalized = source.replace("\r\n", "\n");
        Self {
            chars: normalized.chars().collect(),
            start: 0,
            current: 0,
            line: 1,
            column: 1,
            start_column: 1,
            tokens: Vec::new(),
            errors: Vec::new(),
            indent_stack: vec![0],
            at_line_start: true,
            open_delimiters: Vec::new(),
        }
    }

    pub fn scan_tokens(mut self) -> Result<Vec<Token>, Vec<LexError>> {
        while !self.is_at_end() {
            self.start = self.current;
            self.start_column = self.column;

            if self.at_line_start && self.open_delimiters.is_empty() {
                self.scan_indentation();
                if self.is_at_end() {
                    break;
                }
                if self.peek() == Some('\n') {
                    self.advance();
                    self.line += 1;
                    self.column = 1;
                    self.at_line_start = true;
                    continue;
                }
                if self.peek() == Some('#') {
                    self.skip_comment();
                    continue;
                }
                self.at_line_start = false;
                if self.is_at_end() {
                    break;
                }
                self.start = self.current;
                self.start_column = self.column;
            }

            self.scan_token();
        }

        let unclosed = std::mem::take(&mut self.open_delimiters);
        for (delim, line, column) in unclosed {
            self.error_at(line, column, &format!("Unclosed '{}' delimiter.", delim));
        }

        // A final logical newline makes statement termination predictable.
        if self.tokens.last().map(|t| &t.kind) != Some(&TokenKind::Newline)
            && !self.tokens.is_empty()
        {
            self.add_at(TokenKind::Newline, self.line, self.column);
        }

        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.add_at(TokenKind::Dedent, self.line, self.column);
        }
        self.add_at(TokenKind::Eof, self.line, self.column);

        if self.errors.is_empty() {
            Ok(self.tokens)
        } else {
            Err(self.errors)
        }
    }

    fn scan_indentation(&mut self) {
        let mut width = 0usize;
        while let Some(ch) = self.peek() {
            match ch {
                ' ' => {
                    width += 1;
                    self.advance();
                }
                '\t' => {
                    self.error_at(
                        self.line,
                        self.column,
                        "Tabs are not allowed for indentation; use spaces.",
                    );
                    width += 4;
                    self.advance();
                }
                _ => break,
            }
        }

        // Blank and comment-only lines do not affect indentation.
        if self.is_at_end() || self.peek() == Some('\n') || self.peek() == Some('#') {
            return;
        }

        let current_width = *self.indent_stack.last().unwrap();
        if width > current_width {
            self.indent_stack.push(width);
            self.add_at(TokenKind::Indent, self.line, 1);
        } else if width < current_width {
            while width < *self.indent_stack.last().unwrap() {
                self.indent_stack.pop();
                self.add_at(TokenKind::Dedent, self.line, 1);
            }
            if width != *self.indent_stack.last().unwrap() {
                self.error_at(
                    self.line,
                    1,
                    "Indentation does not match any previous level.",
                );
            }
        }
    }

    fn scan_token(&mut self) {
        let ch = self.advance();
        match ch {
            '(' => {
                self.open_delimiters
                    .push(('(', self.line, self.start_column));
                self.add(TokenKind::LeftParen);
            }
            ')' => {
                match self.open_delimiters.last().copied() {
                    Some(('(', _, _)) => {
                        self.open_delimiters.pop();
                    }
                    _ => self.error("Unmatched ')' delimiter."),
                }
                self.add(TokenKind::RightParen);
            }
            '[' => {
                self.open_delimiters
                    .push(('[', self.line, self.start_column));
                self.add(TokenKind::LeftBracket);
            }
            ']' => {
                match self.open_delimiters.last().copied() {
                    Some(('[', _, _)) => {
                        self.open_delimiters.pop();
                    }
                    _ => self.error("Unmatched ']' delimiter."),
                }
                self.add(TokenKind::RightBracket);
            }
            '{' => {
                self.open_delimiters
                    .push(('{', self.line, self.start_column));
                self.add(TokenKind::LeftBrace);
            }
            '}' => {
                match self.open_delimiters.last().copied() {
                    Some(('{', _, _)) => {
                        self.open_delimiters.pop();
                    }
                    _ => self.error("Unmatched '}' delimiter."),
                }
                self.add(TokenKind::RightBrace);
            }
            ',' => self.add(TokenKind::Comma),
            ':' => self.add(TokenKind::Colon),
            '.' => self.add(TokenKind::Dot),
            '+' => {
                let kind = if self.matches('=') {
                    TokenKind::PlusEqual
                } else {
                    TokenKind::Plus
                };
                self.add(kind);
            }
            '-' => {
                let kind = if self.matches('=') {
                    TokenKind::MinusEqual
                } else {
                    TokenKind::Minus
                };
                self.add(kind);
            }
            '*' => {
                let kind = if self.matches('=') {
                    TokenKind::StarEqual
                } else {
                    TokenKind::Star
                };
                self.add(kind);
            }
            '/' => {
                let kind = if self.matches('=') {
                    TokenKind::SlashEqual
                } else {
                    TokenKind::Slash
                };
                self.add(kind);
            }
            '%' => {
                let kind = if self.matches('=') {
                    TokenKind::PercentEqual
                } else {
                    TokenKind::Percent
                };
                self.add(kind);
            }
            '=' => {
                let kind = if self.matches('=') {
                    TokenKind::EqualEqual
                } else {
                    TokenKind::Equal
                };
                self.add(kind);
            }
            '!' => {
                let kind = if self.matches('=') {
                    TokenKind::BangEqual
                } else {
                    TokenKind::Bang
                };
                self.add(kind);
            }
            '>' => {
                let kind = if self.matches('=') {
                    TokenKind::GreaterEqual
                } else {
                    TokenKind::Greater
                };
                self.add(kind);
            }
            '<' => {
                let kind = if self.matches('=') {
                    TokenKind::LessEqual
                } else {
                    TokenKind::Less
                };
                self.add(kind);
            }
            '"' | '\'' => self.string(ch),
            '#' => self.skip_comment(),
            ' ' | '\t' | '\r' => {}
            '\n' => {
                if self.open_delimiters.is_empty() {
                    self.add(TokenKind::Newline);
                    self.line += 1;
                    self.column = 1;
                    self.at_line_start = true;
                } else {
                    self.line += 1;
                    self.column = 1;
                }
            }
            c if c.is_ascii_digit() => self.number(),
            c if is_identifier_start(c) => self.identifier(),
            _ => self.error(&format!("Unexpected character '{}'.", ch)),
        }
    }

    fn number(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.advance();
        }
        if self.peek() == Some('.') && self.peek_next().is_some_and(|c| c.is_ascii_digit()) {
            self.advance();
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.advance();
            }
        }
        let text: String = self.chars[self.start..self.current].iter().collect();
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => self.add(TokenKind::Number(value)),
            Ok(_) => self.error("Numeric literal overflows 64-bit float range."),
            Err(_) => self.error("Invalid numeric literal."),
        }
    }

    fn string(&mut self, quote: char) {
        // Support triple-quoted multiline strings ("""...""" or '''...''').
        if self.peek() == Some(quote) && self.peek_next() == Some(quote) {
            let start_line = self.line;
            let start_col = self.start_column;
            self.advance();
            self.advance();
            let mut value = String::new();
            while let Some(ch) = self.peek() {
                if ch == quote
                    && self.peek_next() == Some(quote)
                    && self.chars.get(self.current + 2) == Some(&quote)
                {
                    self.advance();
                    self.advance();
                    self.advance();
                    self.add_at(TokenKind::String(value), start_line, start_col);
                    return;
                }
                if ch == '\n' {
                    self.advance();
                    self.line += 1;
                    self.column = 1;
                    value.push('\n');
                } else if ch == '\\' {
                    self.advance();
                    match self.peek() {
                        Some('n') => {
                            self.advance();
                            value.push('\n');
                        }
                        Some('t') => {
                            self.advance();
                            value.push('\t');
                        }
                        Some('r') => {
                            self.advance();
                            value.push('\r');
                        }
                        Some('\\') => {
                            self.advance();
                            value.push('\\');
                        }
                        Some('"') => {
                            self.advance();
                            value.push('"');
                        }
                        Some('\'') => {
                            self.advance();
                            value.push('\'');
                        }
                        Some('\n') => {
                            self.advance();
                            self.line += 1;
                            self.column = 1;
                        }
                        None => break,
                        Some(other) => {
                            self.advance();
                            self.error_at(
                                self.line,
                                self.column.saturating_sub(1),
                                &format!("Unknown escape sequence '\\{}'.", other),
                            );
                        }
                    }
                } else {
                    value.push(self.advance());
                }
            }
            self.error_at(
                start_line,
                start_col,
                "Unterminated multiline string literal.",
            );
            return;
        }

        let mut value = String::new();
        while let Some(ch) = self.peek() {
            if ch == quote {
                self.advance();
                self.add(TokenKind::String(value));
                return;
            }
            if ch == '\n' {
                self.error("Unterminated string literal.");
                return;
            }
            if ch == '\\' {
                self.advance();
                match self.peek() {
                    Some('n') => {
                        self.advance();
                        value.push('\n');
                    }
                    Some('t') => {
                        self.advance();
                        value.push('\t');
                    }
                    Some('r') => {
                        self.advance();
                        value.push('\r');
                    }
                    Some('\\') => {
                        self.advance();
                        value.push('\\');
                    }
                    Some('"') => {
                        self.advance();
                        value.push('"');
                    }
                    Some('\'') => {
                        self.advance();
                        value.push('\'');
                    }
                    Some('\n') | None => break,
                    Some(other) => {
                        self.advance();
                        self.error_at(
                            self.line,
                            self.column.saturating_sub(1),
                            &format!("Unknown escape sequence '\\{}'.", other),
                        );
                    }
                }
            } else {
                value.push(self.advance());
            }
        }
        self.error("Unterminated string literal.");
    }

    fn identifier(&mut self) {
        while self.peek().is_some_and(is_identifier_continue) {
            self.advance();
        }
        let text: String = self.chars[self.start..self.current].iter().collect();
        let kind = match text.as_str() {
            "let" => TokenKind::Let,
            "fn" => TokenKind::Fn,
            "class" => TokenKind::Class,
            "super" => TokenKind::Super,
            "return" => TokenKind::Return,
            "if" => TokenKind::If,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "while" => TokenKind::While,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "try" => TokenKind::Try,
            "catch" => TokenKind::Catch,
            "import" => TokenKind::Import,
            "as" => TokenKind::As,
            "and" => TokenKind::And,
            "or" => TokenKind::Or,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "null" => TokenKind::Null,
            "print" => TokenKind::Print,
            _ => TokenKind::Identifier(text),
        };
        self.add(kind);
    }

    fn skip_comment(&mut self) {
        while self.peek().is_some() && self.peek() != Some('\n') {
            self.advance();
        }
    }

    fn matches(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn advance(&mut self) -> char {
        let ch = self.chars[self.current];
        self.current += 1;
        self.column += 1;
        ch
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.current).copied()
    }
    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.current + 1).copied()
    }
    fn is_at_end(&self) -> bool {
        self.current >= self.chars.len()
    }

    fn add(&mut self, kind: TokenKind) {
        self.add_at(kind, self.line, self.start_column);
    }

    fn add_at(&mut self, kind: TokenKind, line: usize, column: usize) {
        self.tokens.push(Token::new(kind, line, column));
    }

    fn error(&mut self, message: &str) {
        self.error_at(self.line, self.start_column, message);
    }

    fn error_at(&mut self, line: usize, column: usize, message: &str) {
        self.errors.push(LexError {
            message: message.to_string(),
            line,
            column,
        });
    }
}

fn is_identifier_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}
fn is_identifier_continue(c: char) -> bool {
    is_identifier_start(c) || c.is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        Lexer::new(source)
            .scan_tokens()
            .expect("expected valid tokens")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn recognizes_keywords_identifiers_and_numbers() {
        let tokens = Lexer::new("let answer = 42\n").scan_tokens().unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Let);
        assert_eq!(tokens[1].kind, TokenKind::Identifier("answer".into()));
        assert_eq!(tokens[3].kind, TokenKind::Number(42.0));
    }

    #[test]
    fn recognizes_all_keywords_and_identifiers() {
        let src = "let fn if else while true false null print _var name_1 letter iffy\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Let,
                TokenKind::Fn,
                TokenKind::If,
                TokenKind::Else,
                TokenKind::While,
                TokenKind::True,
                TokenKind::False,
                TokenKind::Null,
                TokenKind::Print,
                TokenKind::Identifier("_var".into()),
                TokenKind::Identifier("name_1".into()),
                TokenKind::Identifier("letter".into()),
                TokenKind::Identifier("iffy".into()),
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn recognizes_numbers_operators_and_punctuation() {
        let src = "(1 + 2.5 - 3 * 4 / 5, x: = == ! != < <= > >=)\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::LeftParen,
                TokenKind::Number(1.0),
                TokenKind::Plus,
                TokenKind::Number(2.5),
                TokenKind::Minus,
                TokenKind::Number(3.0),
                TokenKind::Star,
                TokenKind::Number(4.0),
                TokenKind::Slash,
                TokenKind::Number(5.0),
                TokenKind::Comma,
                TokenKind::Identifier("x".into()),
                TokenKind::Colon,
                TokenKind::Equal,
                TokenKind::EqualEqual,
                TokenKind::Bang,
                TokenKind::BangEqual,
                TokenKind::Less,
                TokenKind::LessEqual,
                TokenKind::Greater,
                TokenKind::GreaterEqual,
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn recognizes_indentation_and_nested_dedents() {
        let src = "if true:\n    while false:\n        print(1)\nprint(2)\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::If,
                TokenKind::True,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::While,
                TokenKind::False,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Print,
                TokenKind::LeftParen,
                TokenKind::Number(1.0),
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Dedent,
                TokenKind::Print,
                TokenKind::LeftParen,
                TokenKind::Number(2.0),
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn ignores_blank_and_comment_lines_including_crlf() {
        let src = "if true:\r\n    # inside block\r\n\r\n    print(1)\r\n  \r\n    print(2)\r\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::If,
                TokenKind::True,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Print,
                TokenKind::LeftParen,
                TokenKind::Number(1.0),
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Print,
                TokenKind::LeftParen,
                TokenKind::Number(2.0),
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn ignores_newlines_inside_parentheses() {
        let src = "print(\n    1 +\n    2\n)\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Print,
                TokenKind::LeftParen,
                TokenKind::Number(1.0),
                TokenKind::Plus,
                TokenKind::Number(2.0),
                TokenKind::RightParen,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn recognizes_comments_single_and_double_quoted_strings_and_escapes() {
        let src = "let a = \"hello\\n\\t\\r\\\\\\\"\\'\" # note\nlet b = 'single\\'s'\n";
        assert_eq!(
            kinds(src),
            vec![
                TokenKind::Let,
                TokenKind::Identifier("a".into()),
                TokenKind::Equal,
                TokenKind::String("hello\n\t\r\\\"'".into()),
                TokenKind::Newline,
                TokenKind::Let,
                TokenKind::Identifier("b".into()),
                TokenKind::Equal,
                TokenKind::String("single's".into()),
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn reports_accurate_eof_position() {
        let tokens = Lexer::new("print(1)\n").scan_tokens().unwrap();
        let eof = tokens.last().unwrap();
        assert_eq!(eof, &Token::new(TokenKind::Eof, 2, 1));

        let tokens_no_nl = Lexer::new("let x = 1").scan_tokens().unwrap();
        let eof_no_nl = tokens_no_nl.last().unwrap();
        assert_eq!(eof_no_nl, &Token::new(TokenKind::Eof, 1, 10));
    }

    #[test]
    fn reports_unterminated_string_and_bad_escapes() {
        assert!(Lexer::new("print(\"oops)").scan_tokens().is_err());

        let err_newline = Lexer::new("let s = \"abc\\\nlet x = 1\n")
            .scan_tokens()
            .unwrap_err();
        assert_eq!(err_newline.len(), 1);
        assert_eq!(err_newline[0].line, 1);
        assert!(err_newline[0].message.contains("Unterminated"));

        let err_escape = Lexer::new("let s = \"\\q\"\n").scan_tokens().unwrap_err();
        assert_eq!(err_escape.len(), 1);
        assert!(err_escape[0].message.contains("Unknown escape"));
    }

    #[test]
    fn reports_indentation_and_delimiter_and_character_errors() {
        let tab_err = Lexer::new("if true:\n\tprint(1)\n")
            .scan_tokens()
            .unwrap_err();
        assert!(tab_err.iter().any(|e| e.message.contains("Tabs")));

        let dedent_err = Lexer::new("if true:\n    print(1)\n  print(2)\n")
            .scan_tokens()
            .unwrap_err();
        assert!(dedent_err
            .iter()
            .any(|e| e.message.contains("previous level")));

        let unmatched_close = Lexer::new("print(1))\n").scan_tokens().unwrap_err();
        assert!(unmatched_close
            .iter()
            .any(|e| e.message.contains("Unmatched ')'")));

        let unclosed_open = Lexer::new("print(1 + 2\n").scan_tokens().unwrap_err();
        assert_eq!(unclosed_open[0].line, 1);
        assert_eq!(unclosed_open[0].column, 6);
        assert!(unclosed_open[0].message.contains("Unclosed '('"));

        let unexpected = Lexer::new("let x = @\n").scan_tokens().unwrap_err();
        assert!(unexpected
            .iter()
            .any(|e| e.message.contains("Unexpected character '@'")));
    }

    #[test]
    fn recognizes_triple_quoted_multiline_strings_and_empty_strings() {
        let src = "let a = \"\"\nlet sql = \"\"\"\nSELECT *\nFROM students\n\"\"\"\n";
        let tokens = Lexer::new(src).scan_tokens().unwrap();
        let strings: Vec<&str> = tokens
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::String(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(strings, vec!["", "\nSELECT *\nFROM students\n"]);
    }
}
