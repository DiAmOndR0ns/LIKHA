use likha::interpreter::Interpreter;
use likha::lexer::Lexer;
use likha::parser::Parser;

fn run_program(source: &str) -> String {
    let tokens = Lexer::new(source).scan_tokens().expect("lex failed");
    let program = Parser::new(tokens).parse().expect("parse failed");
    let mut output = Vec::new();
    {
        let mut interp = Interpreter::with_writer(&mut output);
        interp.execute(&program).expect("execution failed");
    }
    String::from_utf8(output).expect("valid utf-8")
}

#[test]
fn executes_hello_example_file() {
    let source = std::fs::read_to_string("examples/hello.src").expect("examples/hello.src missing");
    assert_eq!(run_program(&source), "Hello, World!\n");
}

#[test]
fn executes_full_spec_example_program() {
    let source = "\
let name = \"Romar\"
let age = 22
let active = true

if age >= 18:
    print(\"Adult\")
else:
    print(\"Minor\")

let counter = 0
while counter < 5:
    print(counter)
    counter = counter + 1

fn greet(name):
    print(\"Hello, \" + name)

greet(\"Romar\")
";
    assert_eq!(
        run_program(source),
        "Adult\n0\n1\n2\n3\n4\nHello, Romar\n"
    );
}

#[test]
fn executes_nested_functions_and_shared_state() {
    let source = "\
let total = 0

fn add_to_total(amount):
    total = total + amount

add_to_total(10)
add_to_total(25)
print(total)
";
    assert_eq!(run_program(source), "35\n");
}
