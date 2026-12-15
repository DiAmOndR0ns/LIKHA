use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::value::Value;

pub type EnvRef = Rc<RefCell<Environment>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvError {
    UndefinedVariable(String),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvError::UndefinedVariable(name) => write!(f, "Undefined variable '{}'.", name),
        }
    }
}

#[derive(Debug)]
pub struct Environment {
    values: HashMap<String, Value>,
    parent: Option<EnvRef>,
}

impl Environment {
    pub fn new_global() -> EnvRef {
        Rc::new(RefCell::new(Self {
            values: HashMap::new(),
            parent: None,
        }))
    }

    pub fn new_child(parent: EnvRef) -> EnvRef {
        Rc::new(RefCell::new(Self {
            values: HashMap::new(),
            parent: Some(parent),
        }))
    }

    /// Declares (or shadows) a variable in the current scope.
    pub fn define(&mut self, name: impl Into<String>, value: Value) {
        self.values.insert(name.into(), value);
    }

    /// Looks up a variable in the current scope or any enclosing parent scope.
    pub fn get(&self, name: &str) -> Result<Value, EnvError> {
        if let Some(value) = self.values.get(name) {
            return Ok(value.clone());
        }
        if let Some(parent) = &self.parent {
            return parent.borrow().get(name);
        }
        Err(EnvError::UndefinedVariable(name.to_string()))
    }

    /// Reassigns an existing variable in the nearest enclosing scope where it is defined.
    pub fn assign(&mut self, name: &str, value: Value) -> Result<(), EnvError> {
        if self.values.contains_key(name) {
            self.values.insert(name.to_string(), value);
            return Ok(());
        }
        if let Some(parent) = &self.parent {
            return parent.borrow_mut().assign(name, value);
        }
        Err(EnvError::UndefinedVariable(name.to_string()))
    }

    /// Returns true if `name` is defined directly in this scope (not just in a parent).
    pub fn contains_local(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// Collects visible user-defined local bindings (excluding internal `$`-prefixed names
    /// and built-in functions) for debugger inspection.
    pub fn collect_local_bindings(&self) -> Vec<(String, Value)> {
        let mut seen = HashMap::new();
        if self.parent.is_none() {
            for (name, val) in &self.values {
                if !name.starts_with('$') && !matches!(val, Value::Builtin(_)) {
                    seen.insert(name.clone(), val.clone());
                }
            }
        } else {
            self.collect_non_global_into(&mut seen);
        }
        let mut items: Vec<(String, Value)> = seen.into_iter().collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }

    fn collect_non_global_into(&self, out: &mut HashMap<String, Value>) {
        if self.parent.is_none() {
            return;
        }
        for (name, val) in &self.values {
            if !name.starts_with('$') && !matches!(val, Value::Builtin(_)) {
                out.entry(name.clone()).or_insert_with(|| val.clone());
            }
        }
        if let Some(parent) = &self.parent {
            parent.borrow().collect_non_global_into(out);
        }
    }

    /// Collects user-defined global bindings from the root scope (excluding built-in functions).
    pub fn collect_global_bindings(&self) -> Vec<(String, Value)> {
        if let Some(parent) = &self.parent {
            return parent.borrow().collect_global_bindings();
        }
        let mut items: Vec<(String, Value)> = self
            .values
            .iter()
            .filter(|(name, val)| !name.starts_with('$') && !matches!(val, Value::Builtin(_)))
            .map(|(name, val)| (name.clone(), val.clone()))
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_reads_and_reassigns_in_global_scope() {
        let global = Environment::new_global();
        global.borrow_mut().define("age", Value::Number(22.0));
        assert_eq!(global.borrow().get("age"), Ok(Value::Number(22.0)));
        assert!(global.borrow().contains_local("age"));

        global
            .borrow_mut()
            .assign("age", Value::Number(23.0))
            .unwrap();
        assert_eq!(global.borrow().get("age"), Ok(Value::Number(23.0)));
    }

    #[test]
    fn reports_undefined_variables_on_get_and_assign() {
        let global = Environment::new_global();
        assert_eq!(
            global.borrow().get("missing"),
            Err(EnvError::UndefinedVariable("missing".into()))
        );
        assert_eq!(
            global.borrow_mut().assign("missing", Value::Null),
            Err(EnvError::UndefinedVariable("missing".into()))
        );
    }

    #[test]
    fn child_scope_reads_and_mutates_enclosing_scope() {
        let global = Environment::new_global();
        global.borrow_mut().define("counter", Value::Number(0.0));

        let child = Environment::new_child(Rc::clone(&global));
        assert!(!child.borrow().contains_local("counter"));
        assert_eq!(child.borrow().get("counter"), Ok(Value::Number(0.0)));

        child
            .borrow_mut()
            .assign("counter", Value::Number(1.0))
            .unwrap();
        assert_eq!(global.borrow().get("counter"), Ok(Value::Number(1.0)));
    }

    #[test]
    fn let_in_child_scope_shadows_without_mutating_parent() {
        let global = Environment::new_global();
        global
            .borrow_mut()
            .define("name", Value::String("Romar".into()));

        let child = Environment::new_child(Rc::clone(&global));
        child
            .borrow_mut()
            .define("name", Value::String("Guest".into()));

        assert_eq!(
            child.borrow().get("name"),
            Ok(Value::String("Guest".into()))
        );
        assert_eq!(
            global.borrow().get("name"),
            Ok(Value::String("Romar".into()))
        );
    }

    #[test]
    fn nested_scopes_and_shared_parent_closures() {
        let global = Environment::new_global();
        global.borrow_mut().define("x", Value::Number(10.0));

        let branch_a = Environment::new_child(Rc::clone(&global));
        let branch_b = Environment::new_child(Rc::clone(&global));
        let deep = Environment::new_child(Rc::clone(&branch_a));

        deep.borrow_mut().assign("x", Value::Number(99.0)).unwrap();
        assert_eq!(branch_b.borrow().get("x"), Ok(Value::Number(99.0)));
    }
}
