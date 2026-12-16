use std::io::{self, BufRead, Write};

use crate::diagnostic::{format_lex_error, format_parse_error, format_runtime_error};
use crate::interpreter::Interpreter;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::value::Value;

pub fn start_interactive_repl() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    run_repl(stdin.lock(), stdout, stderr)
}

pub fn run_repl<R: BufRead, W: Write, E: Write>(
    mut input: R,
    output: W,
    mut err_out: E,
) -> io::Result<()> {
    let mut interp = Interpreter::with_writer(output);
    writeln!(
        interp.output_mut(),
        "Likha v{} REPL",
        env!("CARGO_PKG_VERSION")
    )?;
    writeln!(
        interp.output_mut(),
        "Type :help for commands, or :exit to quit."
    )?;

    let mut buffer = String::new();
    let mut in_block = false;
    let mut line = String::new();

    loop {
        let prompt = if buffer.is_empty() { ">> " } else { ".. " };
        write!(interp.output_mut(), "{}", prompt)?;
        interp.output_mut().flush()?;

        line.clear();
        let bytes_read = input.read_line(&mut line)?;
        if bytes_read == 0 {
            if !buffer.is_empty() {
                writeln!(interp.output_mut())?;
                eval_buffer(&mut interp, &buffer, &mut err_out)?;
            }
            break;
        }

        let trimmed_end = line.trim_end_matches(&['\r', '\n'][..]);
        let trimmed = trimmed_end.trim();

        if buffer.is_empty() {
            if trimmed.is_empty() {
                continue;
            }
            match trimmed {
                ":exit" | ":quit" => break,
                ":help" => {
                    writeln!(interp.output_mut(), "REPL commands:")?;
                    writeln!(
                        interp.output_mut(),
                        "  :help          Show this help message"
                    )?;
                    writeln!(
                        interp.output_mut(),
                        "  :reset         Clear all variables and functions"
                    )?;
                    writeln!(interp.output_mut(), "  :exit, :quit   Exit the REPL")?;
                    writeln!(
                        interp.output_mut(),
                        "Tip: For multi-line blocks (if/while/fn), submit an empty line to execute."
                    )?;
                    continue;
                }
                ":reset" => {
                    interp.reset();
                    writeln!(interp.output_mut(), "Environment reset.")?;
                    continue;
                }
                _ => {}
            }

            let info = inspect_line(trimmed_end);
            buffer.push_str(trimmed_end);
            buffer.push('\n');

            if info.ends_with_colon {
                in_block = true;
                continue;
            }
            if paren_balance(&buffer) > 0 {
                continue;
            }

            eval_buffer(&mut interp, &buffer, &mut err_out)?;
            buffer.clear();
            in_block = false;
        } else if trimmed.is_empty() && paren_balance(&buffer) == 0 {
            eval_buffer(&mut interp, &buffer, &mut err_out)?;
            buffer.clear();
            in_block = false;
        } else {
            buffer.push_str(trimmed_end);
            buffer.push('\n');

            let info = inspect_line(trimmed_end);
            if info.ends_with_colon {
                in_block = true;
            }

            if !in_block && paren_balance(&buffer) == 0 {
                eval_buffer(&mut interp, &buffer, &mut err_out)?;
                buffer.clear();
            }
        }
    }

    Ok(())
}

fn eval_buffer<W: Write, E: Write>(
    interp: &mut Interpreter<W>,
    source: &str,
    err_out: &mut E,
) -> io::Result<()> {
    let tokens = match Lexer::new(source).scan_tokens() {
        Ok(tokens) => tokens,
        Err(errors) => {
            for error in &errors {
                writeln!(
                    err_out,
                    "{}",
                    format_lex_error(source, Some("<repl>"), error)
                )?;
            }
            return Ok(());
        }
    };

    let program = match Parser::new(tokens).parse() {
        Ok(program) => program,
        Err(errors) => {
            for error in &errors {
                writeln!(
                    err_out,
                    "{}",
                    format_parse_error(source, Some("<repl>"), error)
                )?;
            }
            return Ok(());
        }
    };

    for stmt in &program.statements {
        match interp.eval_stmt_value(stmt) {
            Ok(Some(value)) if value != Value::Null => {
                writeln!(interp.output_mut(), "{}", value)?;
            }
            Ok(_) => {}
            Err(error) => {
                writeln!(
                    err_out,
                    "{}",
                    format_runtime_error(source, Some("<repl>"), &error)
                )?;
                break;
            }
        }
    }

    Ok(())
}

struct LineInfo {
    ends_with_colon: bool,
}

fn inspect_line(line: &str) -> LineInfo {
    let mut in_quote: Option<char> = None;
    let mut escape = false;
    let mut last_non_ws = None;

    for ch in line.chars() {
        if let Some(q) = in_quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == q {
                in_quote = None;
            }
            last_non_ws = Some(ch);
            continue;
        }

        match ch {
            '"' | '\'' => {
                in_quote = Some(ch);
                last_non_ws = Some(ch);
            }
            '#' => break,
            c if !c.is_whitespace() => last_non_ws = Some(c),
            _ => {}
        }
    }

    LineInfo {
        ends_with_colon: last_non_ws == Some(':'),
    }
}

fn paren_balance(source: &str) -> usize {
    let mut balance = 0usize;
    for line in source.lines() {
        let mut in_quote: Option<char> = None;
        let mut escape = false;
        for ch in line.chars() {
            if let Some(q) = in_quote {
                if escape {
                    escape = false;
                } else if ch == '\\' {
                    escape = true;
                } else if ch == q {
                    in_quote = None;
                }
                continue;
            }
            match ch {
                '"' | '\'' => in_quote = Some(ch),
                '#' => break,
                '(' | '[' | '{' => balance += 1,
                ')' | ']' | '}' => balance = balance.saturating_sub(1),
                _ => {}
            }
        }
    }
    balance
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn repl_evaluates_expressions_blocks_commands_and_recovers_from_errors() {
        let session = "\
let x = 10
x + 5
if x > 5:
    print(\"big\")
else:
    print(\"small\")

10 / 0
x
:reset
x
:exit
";
        let mut out = Vec::new();
        let mut err = Vec::new();
        run_repl(Cursor::new(session), &mut out, &mut err).unwrap();

        let stdout = String::from_utf8(out).unwrap();
        let stderr = String::from_utf8(err).unwrap();

        assert!(stdout.contains("15\n"));
        assert!(stdout.contains("big\n"));
        assert!(stdout.contains("10\n"));
        assert!(stdout.contains("Environment reset.\n"));
        assert!(stderr.contains("Division by zero."));
        assert!(stderr.contains("Undefined variable 'x'."));
    }
}
