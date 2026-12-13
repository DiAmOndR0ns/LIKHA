use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use crate::ast::Stmt;
use crate::bytecode::FunctionChunk;
use crate::environment::EnvRef;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Len,
    Str,
    Num,
    TypeOf,
    Range,
    Push,
    Pop,
    Input,
    Keys,
    Values,
    Remove,
    Split,
    Join,
    Abs,
    Min,
    Max,
}

impl Builtin {
    pub fn name(self) -> &'static str {
        match self {
            Builtin::Len => "len",
            Builtin::Str => "str",
            Builtin::Num => "num",
            Builtin::TypeOf => "type_of",
            Builtin::Range => "range",
            Builtin::Push => "push",
            Builtin::Pop => "pop",
            Builtin::Input => "input",
            Builtin::Keys => "keys",
            Builtin::Values => "values",
            Builtin::Remove => "remove",
            Builtin::Split => "split",
            Builtin::Join => "join",
            Builtin::Abs => "abs",
            Builtin::Min => "min",
            Builtin::Max => "max",
        }
    }

    pub fn all() -> &'static [Builtin] {
        &[
            Builtin::Len,
            Builtin::Str,
            Builtin::Num,
            Builtin::TypeOf,
            Builtin::Range,
            Builtin::Push,
            Builtin::Pop,
            Builtin::Input,
            Builtin::Keys,
            Builtin::Values,
            Builtin::Remove,
            Builtin::Split,
            Builtin::Join,
            Builtin::Abs,
            Builtin::Min,
            Builtin::Max,
        ]
    }
}

#[derive(Clone)]
pub struct FunctionValue {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub closure: EnvRef,
}

impl fmt::Debug for FunctionValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<fn {}({})>", self.name, self.params.join(", "))
    }
}

impl PartialEq for FunctionValue {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.params == other.params
            && self.body == other.body
            && Rc::ptr_eq(&self.closure, &other.closure)
    }
}

#[derive(Debug, Clone)]
pub enum UpvalueState {
    Open(usize),
    Closed(Value),
}

pub type UpvalueRef = Rc<RefCell<UpvalueState>>;

#[derive(Clone)]
pub struct ClosureValue {
    pub chunk: Rc<FunctionChunk>,
    pub upvalues: Vec<UpvalueRef>,
}

impl fmt::Debug for ClosureValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<fn {}/{}>", self.chunk.name, self.chunk.arity)
    }
}

impl PartialEq for ClosureValue {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.chunk, &other.chunk)
            && self.upvalues.len() == other.upvalues.len()
            && self
                .upvalues
                .iter()
                .zip(other.upvalues.iter())
                .all(|(a, b)| Rc::ptr_eq(a, b))
    }
}

#[derive(Debug, Clone)]
pub enum Value {
    Number(f64),
    String(String),
    Bool(bool),
    Null,
    List(Rc<RefCell<Vec<Value>>>),
    Dict(Rc<RefCell<Vec<(String, Value)>>>),
    Function(Rc<FunctionValue>),
    Closure(Rc<ClosureValue>),
    Builtin(Builtin),
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Null, Value::Null) => true,
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b) || *a.borrow() == *b.borrow(),
            (Value::Dict(a), Value::Dict(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let lhs = a.borrow();
                let rhs = b.borrow();
                if lhs.len() != rhs.len() {
                    return false;
                }
                lhs.iter()
                    .all(|(k, v)| rhs.iter().any(|(rk, rv)| rk == k && rv == v))
            }
            (Value::Function(a), Value::Function(b)) => a == b,
            (Value::Closure(a), Value::Closure(b)) => a == b,
            (Value::Builtin(a), Value::Builtin(b)) => a == b,
            _ => false,
        }
    }
}

impl Value {
    pub fn new_list(items: Vec<Value>) -> Self {
        Value::List(Rc::new(RefCell::new(items)))
    }

    pub fn new_dict(entries: Vec<(String, Value)>) -> Self {
        Value::Dict(Rc::new(RefCell::new(entries)))
    }

    pub fn new_function(func: FunctionValue) -> Self {
        Value::Function(Rc::new(func))
    }

    pub fn new_closure(closure: ClosureValue) -> Self {
        Value::Closure(Rc::new(closure))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Number(_) => "Number",
            Value::String(_) => "String",
            Value::Bool(_) => "Boolean",
            Value::Null => "Null",
            Value::List(_) => "List",
            Value::Dict(_) => "Dict",
            Value::Function(_) | Value::Closure(_) => "Function",
            Value::Builtin(_) => "Builtin",
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Null => false,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            Value::List(items) => !items.borrow().is_empty(),
            Value::Dict(entries) => !entries.borrow().is_empty(),
            Value::Function(_) | Value::Closure(_) | Value::Builtin(_) => true,
        }
    }

    fn format_repr(&self) -> String {
        match self {
            Value::String(s) => format!("{:?}", s),
            other => other.to_string(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Number(n) => {
                if n.fract() == 0.0 && n.is_finite() {
                    if *n == 0.0 {
                        write!(f, "0")
                    } else {
                        write!(f, "{:.0}", n)
                    }
                } else {
                    write!(f, "{}", n)
                }
            }
            Value::String(s) => write!(f, "{}", s),
            Value::Bool(b) => write!(f, "{}", b),
            Value::Null => write!(f, "null"),
            Value::List(items) => {
                let parts: Vec<String> = items.borrow().iter().map(Value::format_repr).collect();
                write!(f, "[{}]", parts.join(", "))
            }
            Value::Dict(entries) => {
                let parts: Vec<String> = entries
                    .borrow()
                    .iter()
                    .map(|(k, v)| format!("{:?}: {}", k, v.format_repr()))
                    .collect();
                write!(f, "{{{}}}", parts.join(", "))
            }
            Value::Function(func) => write!(f, "<fn {}>", func.name),
            Value::Closure(closure) => write!(f, "<fn {}>", closure.chunk.name),
            Value::Builtin(builtin) => write!(f, "<builtin {}>", builtin.name()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::Environment;

    #[test]
    fn formats_values_for_display() {
        assert_eq!(Value::Number(42.0).to_string(), "42");
        assert_eq!(Value::Number(-0.0).to_string(), "0");
        assert_eq!(Value::Number(3.14).to_string(), "3.14");
        assert_eq!(Value::String("Romar".into()).to_string(), "Romar");
        assert_eq!(Value::Bool(true).to_string(), "true");
        assert_eq!(Value::Bool(false).to_string(), "false");
        assert_eq!(Value::Null.to_string(), "null");

        let func = FunctionValue {
            name: "greet".into(),
            params: vec!["name".into()],
            body: vec![],
            closure: Environment::new_global(),
        };
        assert_eq!(Value::new_function(func).to_string(), "<fn greet>");
    }

    #[test]
    fn evaluates_truthiness() {
        assert!(!Value::Bool(false).is_truthy());
        assert!(!Value::Null.is_truthy());
        assert!(!Value::Number(0.0).is_truthy());
        assert!(!Value::Number(f64::NAN).is_truthy());
        assert!(!Value::String(String::new()).is_truthy());

        assert!(Value::Bool(true).is_truthy());
        assert!(Value::Number(1.0).is_truthy());
        assert!(Value::Number(-5.5).is_truthy());
        assert!(Value::String("hi".into()).is_truthy());

        let func = FunctionValue {
            name: "f".into(),
            params: vec![],
            body: vec![],
            closure: Environment::new_global(),
        };
        assert!(Value::new_function(func).is_truthy());
    }

    #[test]
    fn compares_values_including_self_referential_closures() {
        assert_eq!(Value::Number(5.0), Value::Number(5.0));
        assert_ne!(Value::Number(5.0), Value::String("5".into()));
        assert_eq!(Value::Null, Value::Null);

        // Storing a function inside its own closure must not overflow on Debug or PartialEq.
        let env = Environment::new_global();
        let func = Value::new_function(FunctionValue {
            name: "rec".into(),
            params: vec!["n".into()],
            body: vec![],
            closure: Rc::clone(&env),
        });
        env.borrow_mut().define("rec", func.clone());

        let fetched = env.borrow().get("rec").unwrap();
        assert_eq!(func, fetched);
        assert_eq!(format!("{:?}", fetched), "Function(<fn rec(n)>)");
    }

    #[test]
    fn reports_type_names() {
        assert_eq!(Value::Number(1.0).type_name(), "Number");
        assert_eq!(Value::String("a".into()).type_name(), "String");
        assert_eq!(Value::Bool(true).type_name(), "Boolean");
        assert_eq!(Value::Null.type_name(), "Null");
        let func = FunctionValue {
            name: "f".into(),
            params: vec![],
            body: vec![],
            closure: Environment::new_global(),
        };
        assert_eq!(Value::new_function(func).type_name(), "Function");
    }
}
