use crate::compiler::CompileError;
use crate::interpreter::RuntimeError;
use crate::lexer::LexError;
use crate::llvm_ir::LlvmError;
use crate::parser::ParseError;
use crate::sema::SemanticError;

pub fn format_diagnostic(
    source: &str,
    file_name: Option<&str>,
    stage: &str,
    line: usize,
    column: usize,
    message: &str,
) -> String {
    let normalized = source.replace("\r\n", "\n");
    let location = match file_name {
        Some(name) => format!("{}:{}:{}", name, line, column),
        None => format!("line {}, column {}", line, column),
    };

    let mut out = format!("{}: {}\n  --> {}", stage, message, location);

    if line >= 1 {
        if let Some(source_line) = normalized.lines().nth(line - 1) {
            let line_num = line.to_string();
            let gutter = " ".repeat(line_num.len());
            let caret_offset = column.saturating_sub(1);
            let caret_pad = " ".repeat(caret_offset);
            out.push_str(&format!(
                "\n {} |\n {} | {}\n {} | {}^",
                gutter, line_num, source_line, gutter, caret_pad
            ));
        }
    }

    out
}

pub fn format_lex_error(source: &str, file_name: Option<&str>, error: &LexError) -> String {
    format_diagnostic(
        source,
        file_name,
        "Lex error",
        error.line,
        error.column,
        &error.message,
    )
}

pub fn format_parse_error(source: &str, file_name: Option<&str>, error: &ParseError) -> String {
    format_diagnostic(
        source,
        file_name,
        "Parse error",
        error.line,
        error.column,
        &error.message,
    )
}

pub fn format_semantic_error(
    source: &str,
    file_name: Option<&str>,
    error: &SemanticError,
) -> String {
    format_diagnostic(
        source,
        file_name,
        "Semantic error",
        error.line,
        error.column,
        &error.message,
    )
}

pub fn format_compile_error(source: &str, file_name: Option<&str>, error: &CompileError) -> String {
    format_diagnostic(
        source,
        file_name,
        "Compile error",
        error.line,
        error.column,
        &error.message,
    )
}

pub fn format_llvm_error(source: &str, file_name: Option<&str>, error: &LlvmError) -> String {
    format_diagnostic(
        source,
        file_name,
        "LLVM codegen error",
        error.line,
        error.column,
        &error.message,
    )
}

pub fn format_runtime_error(source: &str, file_name: Option<&str>, error: &RuntimeError) -> String {
    format_diagnostic(
        source,
        file_name,
        "Runtime error",
        error.line,
        error.column,
        &error.message,
    )
}

/// Returns the closest matching identifier within a small Levenshtein edit distance
/// to power "Did you mean '...'?" diagnostic hints.
pub fn suggest_similar<'a>(
    target: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    if target.len() < 2 {
        return None;
    }
    let max_dist = if target.len() <= 4 {
        1
    } else if target.len() <= 8 {
        2
    } else {
        3
    };
    let target_lower = target.to_ascii_lowercase();
    let mut best: Option<(usize, &str)> = None;

    for cand in candidates {
        if cand == target || cand.starts_with("__likha_") || cand == "__native_module" {
            continue;
        }
        let dist = levenshtein(&target_lower, &cand.to_ascii_lowercase());
        if dist <= max_dist && best.is_none_or(|(best_d, _)| dist < best_d) {
            best = Some((dist, cand));
        }
    }

    best.map(|(_, s)| s.to_string())
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = if a_chars[i - 1] == b_chars[j - 1] {
                0
            } else {
                1
            };
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_diagnostic_with_source_line_and_caret() {
        let source = "let x = 10\nprint(x / 0)\n";
        let err = RuntimeError {
            message: "Division by zero.".into(),
            line: 2,
            column: 9,
        };
        let rendered = format_runtime_error(source, Some("test.src"), &err);
        assert!(rendered.contains("Runtime error: Division by zero."));
        assert!(rendered.contains("--> test.src:2:9"));
        assert!(rendered.contains("2 | print(x / 0)"));
        assert!(rendered.contains("  |         ^"));
    }

    #[test]
    fn handles_eof_line_past_end_of_source_gracefully() {
        let source = "let x = 1\n";
        let rendered = format_diagnostic(source, None, "Parse error", 2, 1, "Unexpected EOF.");
        assert!(rendered.contains("Parse error: Unexpected EOF."));
        assert!(rendered.contains("--> line 2, column 1"));
    }
}
