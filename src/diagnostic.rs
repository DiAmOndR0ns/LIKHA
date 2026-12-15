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

pub fn format_semantic_error(source: &str, file_name: Option<&str>, error: &SemanticError) -> String {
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
