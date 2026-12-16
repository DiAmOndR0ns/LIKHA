use crate::lexer::Lexer;
use crate::parser::Parser;

/// Formats Likha source code with canonical 4-space indentation, consistent operator/comma
/// spacing, comment preservation, and verbatim multiline triple-quoted strings.
/// Validates syntax first so malformed code is never silently corrupted.
pub fn format_source(source: &str) -> Result<String, String> {
    let tokens = Lexer::new(source).scan_tokens().map_err(|errs| {
        errs.into_iter()
            .map(|e| format!("[line {}, col {}] {}", e.line, e.column, e.message))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    Parser::new(tokens).parse().map_err(|errs| {
        errs.into_iter()
            .map(|e| format!("[line {}, col {}] {}", e.line, e.column, e.message))
            .collect::<Vec<_>>()
            .join("\n")
    })?;

    let normalized = source.replace("\r\n", "\n");
    let mut out_lines: Vec<String> = Vec::new();
    let mut indent_stack: Vec<usize> = vec![0];
    let mut delim_depth: usize = 0;
    let mut in_triple_quote: Option<char> = None;
    let mut consecutive_blanks: usize = 0;

    for raw_line in normalized.split('\n') {
        if let Some(q) = in_triple_quote {
            // Preserve lines inside triple-quoted multiline strings verbatim.
            out_lines.push(raw_line.trim_end_matches('\r').to_string());
            if closes_triple_quote(raw_line, q) {
                in_triple_quote = None;
                delim_depth = update_delim_depth_after_triple_close(raw_line, q, delim_depth);
            }
            consecutive_blanks = 0;
            continue;
        }

        let trimmed_end = raw_line.trim_end();
        let trimmed = trimmed_end.trim_start_matches(' ');

        if trimmed.is_empty() {
            if !out_lines.is_empty() && consecutive_blanks == 0 {
                out_lines.push(String::new());
                consecutive_blanks += 1;
            }
            continue;
        }
        consecutive_blanks = 0;

        let leading_spaces = trimmed_end.len() - trimmed.len();

        // Full-line comment: align with nearest known indent level cleanly.
        if trimmed.starts_with('#') {
            let level = if delim_depth > 0 {
                (indent_stack.len() - 1) + delim_depth
            } else {
                map_comment_indent_level(&indent_stack, leading_spaces)
            };
            out_lines.push(format!("{}{}", " ".repeat(level * 4), trimmed));
            continue;
        }

        let line_level = if delim_depth == 0 {
            let current_width = *indent_stack.last().unwrap_or(&0);
            if leading_spaces > current_width {
                indent_stack.push(leading_spaces);
            } else if leading_spaces < current_width {
                while indent_stack.len() > 1 && *indent_stack.last().unwrap() > leading_spaces {
                    indent_stack.pop();
                }
            }
            indent_stack.len() - 1
        } else {
            let starts_with_closer = matches!(trimmed.chars().next(), Some(')' | ']' | '}'));
            let block_level = indent_stack.len() - 1;
            if starts_with_closer {
                block_level + delim_depth.saturating_sub(1)
            } else {
                block_level + delim_depth
            }
        };

        let (formatted, opened_triple, next_delim_depth) = format_line_body(trimmed, delim_depth);
        out_lines.push(format!("{}{}", " ".repeat(line_level * 4), formatted));
        in_triple_quote = opened_triple;
        delim_depth = next_delim_depth;
    }

    while out_lines.last().is_some_and(|l| l.is_empty()) {
        out_lines.pop();
    }

    if out_lines.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("{}\n", out_lines.join("\n")))
    }
}

fn map_comment_indent_level(indent_stack: &[usize], leading_spaces: usize) -> usize {
    if leading_spaces == 0 {
        return 0;
    }
    for (i, &w) in indent_stack.iter().enumerate().rev() {
        if leading_spaces >= w {
            if leading_spaces > w && i + 1 == indent_stack.len() {
                return i + 1;
            }
            return i;
        }
    }
    0
}

fn closes_triple_quote(line: &str, quote: char) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if i + 2 < chars.len()
            && chars[i] == quote
            && chars[i + 1] == quote
            && chars[i + 2] == quote
        {
            return true;
        }
        i += 1;
    }
    false
}

fn update_delim_depth_after_triple_close(line: &str, quote: char, mut depth: usize) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut after_close = false;
    while i < chars.len() {
        if !after_close {
            if chars[i] == '\\' {
                i += 2;
                continue;
            }
            if i + 2 < chars.len()
                && chars[i] == quote
                && chars[i + 1] == quote
                && chars[i + 2] == quote
            {
                after_close = true;
                i += 3;
                continue;
            }
            i += 1;
        } else {
            match chars[i] {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                '#' => break,
                _ => {}
            }
            i += 1;
        }
    }
    depth
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PieceKind {
    Word,
    Number,
    String,
    Op,
    OpenDelim,
    CloseDelim,
    Comma,
    Colon,
    Dot,
    Bang,
}

#[derive(Debug, Clone)]
struct Piece {
    kind: PieceKind,
    text: String,
}

fn format_line_body(line: &str, initial_delim_depth: usize) -> (String, Option<char>, usize) {
    let chars: Vec<char> = line.chars().collect();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut trailing_comment: Option<String> = None;
    let mut opened_triple: Option<char> = None;
    let mut delim_depth = initial_delim_depth;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '#' {
            trailing_comment = Some(chars[i..].iter().collect());
            break;
        }
        // Triple-quoted string
        if (ch == '"' || ch == '\'')
            && i + 2 < chars.len()
            && chars[i + 1] == ch
            && chars[i + 2] == ch
        {
            let start = i;
            i += 3;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i = (i + 2).min(chars.len());
                    continue;
                }
                if i + 2 < chars.len() && chars[i] == ch && chars[i + 1] == ch && chars[i + 2] == ch
                {
                    i += 3;
                    closed = true;
                    break;
                }
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            pieces.push(Piece {
                kind: PieceKind::String,
                text,
            });
            if !closed {
                opened_triple = Some(ch);
                break;
            }
            continue;
        }
        // Single-line string
        if ch == '"' || ch == '\'' {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i = (i + 2).min(chars.len());
                    continue;
                }
                if chars[i] == ch {
                    i += 1;
                    break;
                }
                i += 1;
            }
            pieces.push(Piece {
                kind: PieceKind::String,
                text: chars[start..i].iter().collect(),
            });
            continue;
        }
        // Number
        if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            pieces.push(Piece {
                kind: PieceKind::Number,
                text: chars[start..i].iter().collect(),
            });
            continue;
        }
        // Identifier or keyword
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            pieces.push(Piece {
                kind: PieceKind::Word,
                text: chars[start..i].iter().collect(),
            });
            continue;
        }
        // Two-character operators
        if i + 1 < chars.len() {
            let pair: String = chars[i..i + 2].iter().collect();
            if matches!(
                pair.as_str(),
                "==" | "!=" | "<=" | ">=" | "+=" | "-=" | "*=" | "/=" | "%="
            ) {
                pieces.push(Piece {
                    kind: PieceKind::Op,
                    text: pair,
                });
                i += 2;
                continue;
            }
        }
        // Single-character punctuation / operators
        let kind = match ch {
            '(' | '[' | '{' => {
                delim_depth += 1;
                PieceKind::OpenDelim
            }
            ')' | ']' | '}' => {
                delim_depth = delim_depth.saturating_sub(1);
                PieceKind::CloseDelim
            }
            ',' => PieceKind::Comma,
            ':' => PieceKind::Colon,
            '.' => PieceKind::Dot,
            '!' => PieceKind::Bang,
            _ => PieceKind::Op,
        };
        pieces.push(Piece {
            kind,
            text: ch.to_string(),
        });
        i += 1;
    }

    let mut out = String::new();
    for idx in 0..pieces.len() {
        let cur = &pieces[idx];
        if idx > 0 {
            let prev = &pieces[idx - 1];
            let prev_prev = if idx >= 2 {
                Some(&pieces[idx - 2])
            } else {
                None
            };
            if needs_space_between(prev_prev, prev, cur) {
                out.push(' ');
            }
        }
        out.push_str(&cur.text);
    }

    if let Some(comment) = trailing_comment {
        if !out.is_empty() {
            out.push_str("  ");
        }
        out.push_str(&comment);
    }

    (out, opened_triple, delim_depth)
}

fn is_unary_minus(prev_prev: Option<&Piece>, prev: &Piece) -> bool {
    if prev.text != "-" {
        return false;
    }
    match prev_prev {
        None => true,
        Some(pp) => {
            matches!(
                pp.kind,
                PieceKind::Op
                    | PieceKind::OpenDelim
                    | PieceKind::Comma
                    | PieceKind::Colon
                    | PieceKind::Bang
            ) || is_expr_prefix_keyword(&pp.text)
        }
    }
}

fn is_expr_prefix_keyword(word: &str) -> bool {
    matches!(
        word,
        "let"
            | "return"
            | "if"
            | "elif"
            | "while"
            | "for"
            | "in"
            | "and"
            | "or"
            | "import"
            | "as"
            | "catch"
    )
}

fn needs_space_between(prev_prev: Option<&Piece>, prev: &Piece, cur: &Piece) -> bool {
    // Never space around `.`
    if prev.kind == PieceKind::Dot || cur.kind == PieceKind::Dot {
        return false;
    }
    // Never space right after `(`, `[`, `{` or right before `)`, `]`, `}`, `,`, `:`
    if prev.kind == PieceKind::OpenDelim {
        return false;
    }
    if matches!(
        cur.kind,
        PieceKind::CloseDelim | PieceKind::Comma | PieceKind::Colon
    ) {
        return false;
    }
    // Never space right after unary `!` or unary `-`
    if prev.kind == PieceKind::Bang || is_unary_minus(prev_prev, prev) {
        return false;
    }
    // Always space after `,` and `:` (when followed by another token on the same line)
    if matches!(prev.kind, PieceKind::Comma | PieceKind::Colon) {
        return true;
    }
    // `(` / `[` / `{` following a token
    if cur.kind == PieceKind::OpenDelim {
        if cur.text == "{" {
            return true;
        }
        if prev.kind == PieceKind::Word {
            return is_expr_prefix_keyword(&prev.text);
        }
        if matches!(prev.kind, PieceKind::CloseDelim) {
            return false;
        }
        return true;
    }
    // Binary/assignment operators get spaces on both sides
    if prev.kind == PieceKind::Op || cur.kind == PieceKind::Op {
        return true;
    }
    // Unary `!` following a keyword/value gets a space
    if cur.kind == PieceKind::Bang {
        return true;
    }
    // Adjacent words/numbers/strings (`let x`, `fn foo`, `import "a" as b`)
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_indentation_operators_comments_and_is_idempotent() {
        let messy = "\
import database
let x=1+2*3  # math
fn greet(name,age):
  if age>=18 and !false:
    let neg=-age
    print(\"Hi \"+name)
  else:
    print(xs[-1])


let d={\"a\":1,\"b\":2}
";
        let expected = "\
import database
let x = 1 + 2 * 3  # math
fn greet(name, age):
    if age >= 18 and !false:
        let neg = -age
        print(\"Hi \" + name)
    else:
        print(xs[-1])

let d = {\"a\": 1, \"b\": 2}
";
        let formatted = format_source(messy).expect("format failed");
        assert_eq!(formatted, expected);
        // Formatting an already-formatted file must be strictly idempotent.
        assert_eq!(format_source(&formatted).unwrap(), formatted);
    }

    #[test]
    fn preserves_triple_quoted_multiline_sql_verbatim() {
        let src = "\
db.execute(\"\"\"
    SELECT id, name
    FROM students
    WHERE id = ?
\"\"\", [1])
";
        let formatted = format_source(src).expect("format failed");
        assert_eq!(formatted, src);
    }
}
