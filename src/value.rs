use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::ast::Stmt;
use crate::bytecode::FunctionChunk;
use crate::database::DatabaseHandle;
use crate::environment::EnvRef;
use crate::http::HttpServerHandle;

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
    ReadFile,
    WriteFile,
    FileExists,
    Args,
    EnvGet,
    Slice,
    Trim,
    Upper,
    Lower,
    Replace,
    IsInstance,
    Items,
    Enumerate,
    Tuple,
    List,
    JsonParse,
    JsonStringify,
    Cwd,
    ListDir,
    MakeDir,
    DeleteFile,
    TimeMs,
    Sleep,
    Shell,
    HttpServe,
    NativeModule,
    DbConnect,
    DbExecute,
    DbQuery,
    DbQueryOne,
    DbBegin,
    DbCommit,
    DbRollback,
    DbClose,
    DbIsOpen,
    DbLastInsertId,
    DbMigrate,
    HttpCreateServer,
    HttpJson,
    HttpText,
    HttpHtml,
    HttpResponse,
    HttpClientGet,
    HttpClientPost,
    HttpClientRequest,
    HttpServerGet,
    HttpServerPost,
    HttpServerPut,
    HttpServerPatch,
    HttpServerDelete,
    HttpServerRoute,
    HttpServerUse,
    HttpServerAfter,
    HttpServerNotFound,
    HttpServerEnableCors,
    HttpServerRoutes,
    HttpServerStart,
    CryptoSha256,
    CryptoHmacSha256,
    CryptoRandomHex,
    CryptoHashPassword,
    CryptoVerifyPassword,
    CryptoJwtSign,
    CryptoJwtVerify,
    CryptoConstantTimeEq,
    EnvRequire,
    EnvLoad,
    DbSetBusyTimeout,
    DbCheckpoint,
    HttpServerSetMaxBodySize,
    HttpServerSetTimeout,
    HttpServerSetMaxConcurrent,
    HttpServerEnableSecurityHeaders,
    HttpServerStop,
    LogSetLevel,
    LogSetFormat,
    LogDebug,
    LogInfo,
    LogWarn,
    LogError,
    HttpClientPut,
    HttpClientPatch,
    HttpClientDelete,
    DbScalar,
    DbTables,
    DtNow,
    DtNowMs,
    DtNowIso,
    DtFormatIso,
    DtParseIso,
    DtParts,
    DtFromParts,
    DtAddSeconds,
    DtDiffSeconds,
    PathJoin,
    PathNormalize,
    PathBasename,
    PathDirname,
    PathExtension,
    PathStem,
    PathIsAbs,
    PathResolve,
    PathExists,
    PathIsFile,
    PathIsDir,
    ColUnique,
    ColSort,
    ColReverse,
    ColFlatten,
    ColChunk,
    ColZip,
    ColCounter,
    ColMerge,
    ColSetUnion,
    ColSetIntersect,
    ColSetDiff,
    TestAssert,
    TestAssertEq,
    TestAssertNe,
    TestAssertContains,
    TestFail,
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
            Builtin::ReadFile => "read_file",
            Builtin::WriteFile => "write_file",
            Builtin::FileExists => "file_exists",
            Builtin::Args => "args",
            Builtin::EnvGet => "env_get",
            Builtin::Slice => "slice",
            Builtin::Trim => "trim",
            Builtin::Upper => "upper",
            Builtin::Lower => "lower",
            Builtin::Replace => "replace",
            Builtin::IsInstance => "is_instance",
            Builtin::Items => "items",
            Builtin::Enumerate => "enumerate",
            Builtin::Tuple => "tuple",
            Builtin::List => "list",
            Builtin::JsonParse => "json_parse",
            Builtin::JsonStringify => "json_stringify",
            Builtin::Cwd => "cwd",
            Builtin::ListDir => "list_dir",
            Builtin::MakeDir => "make_dir",
            Builtin::DeleteFile => "delete_file",
            Builtin::TimeMs => "time_ms",
            Builtin::Sleep => "sleep",
            Builtin::Shell => "shell",
            Builtin::HttpServe => "http_serve",
            Builtin::NativeModule => "__native_module",
            Builtin::DbConnect => "database.connect",
            Builtin::DbExecute => "db.execute",
            Builtin::DbQuery => "db.query",
            Builtin::DbQueryOne => "db.query_one",
            Builtin::DbBegin => "db.begin",
            Builtin::DbCommit => "db.commit",
            Builtin::DbRollback => "db.rollback",
            Builtin::DbClose => "db.close",
            Builtin::DbIsOpen => "db.is_open",
            Builtin::DbLastInsertId => "db.last_insert_id",
            Builtin::DbMigrate => "db.migrate",
            Builtin::HttpCreateServer => "http.create_server",
            Builtin::HttpJson => "http.json",
            Builtin::HttpText => "http.text",
            Builtin::HttpHtml => "http.html",
            Builtin::HttpResponse => "http.response",
            Builtin::HttpClientGet => "http.get",
            Builtin::HttpClientPost => "http.post",
            Builtin::HttpClientRequest => "http.request",
            Builtin::HttpServerGet => "server.get",
            Builtin::HttpServerPost => "server.post",
            Builtin::HttpServerPut => "server.put",
            Builtin::HttpServerPatch => "server.patch",
            Builtin::HttpServerDelete => "server.delete",
            Builtin::HttpServerRoute => "server.route",
            Builtin::HttpServerUse => "server.use",
            Builtin::HttpServerAfter => "server.after",
            Builtin::HttpServerNotFound => "server.not_found",
            Builtin::HttpServerEnableCors => "server.enable_cors",
            Builtin::HttpServerRoutes => "server.routes",
            Builtin::HttpServerStart => "server.start",
            Builtin::CryptoSha256 => "crypto.sha256",
            Builtin::CryptoHmacSha256 => "crypto.hmac_sha256",
            Builtin::CryptoRandomHex => "crypto.random_hex",
            Builtin::CryptoHashPassword => "crypto.hash_password",
            Builtin::CryptoVerifyPassword => "crypto.verify_password",
            Builtin::CryptoJwtSign => "crypto.jwt_sign",
            Builtin::CryptoJwtVerify => "crypto.jwt_verify",
            Builtin::CryptoConstantTimeEq => "crypto.constant_time_eq",
            Builtin::EnvRequire => "env_require",
            Builtin::EnvLoad => "env_load",
            Builtin::DbSetBusyTimeout => "db.set_busy_timeout",
            Builtin::DbCheckpoint => "db.checkpoint",
            Builtin::HttpServerSetMaxBodySize => "server.set_max_body_size",
            Builtin::HttpServerSetTimeout => "server.set_timeout",
            Builtin::HttpServerSetMaxConcurrent => "server.set_max_concurrent",
            Builtin::HttpServerEnableSecurityHeaders => "server.enable_security_headers",
            Builtin::HttpServerStop => "server.stop",
            Builtin::LogSetLevel => "logging.set_level",
            Builtin::LogSetFormat => "logging.set_format",
            Builtin::LogDebug => "logging.debug",
            Builtin::LogInfo => "logging.info",
            Builtin::LogWarn => "logging.warn",
            Builtin::LogError => "logging.error",
            Builtin::HttpClientPut => "http.put",
            Builtin::HttpClientPatch => "http.patch",
            Builtin::HttpClientDelete => "http.delete",
            Builtin::DbScalar => "db.scalar",
            Builtin::DbTables => "db.tables",
            Builtin::DtNow => "datetime.now",
            Builtin::DtNowMs => "datetime.now_ms",
            Builtin::DtNowIso => "datetime.now_iso",
            Builtin::DtFormatIso => "datetime.format_iso",
            Builtin::DtParseIso => "datetime.parse_iso",
            Builtin::DtParts => "datetime.parts",
            Builtin::DtFromParts => "datetime.from_parts",
            Builtin::DtAddSeconds => "datetime.add_seconds",
            Builtin::DtDiffSeconds => "datetime.diff_seconds",
            Builtin::PathJoin => "path.join",
            Builtin::PathNormalize => "path.normalize",
            Builtin::PathBasename => "path.basename",
            Builtin::PathDirname => "path.dirname",
            Builtin::PathExtension => "path.extension",
            Builtin::PathStem => "path.stem",
            Builtin::PathIsAbs => "path.is_abs",
            Builtin::PathResolve => "path.resolve",
            Builtin::PathExists => "path.exists",
            Builtin::PathIsFile => "path.is_file",
            Builtin::PathIsDir => "path.is_dir",
            Builtin::ColUnique => "collections.unique",
            Builtin::ColSort => "collections.sort",
            Builtin::ColReverse => "collections.reverse",
            Builtin::ColFlatten => "collections.flatten",
            Builtin::ColChunk => "collections.chunk",
            Builtin::ColZip => "collections.zip",
            Builtin::ColCounter => "collections.counter",
            Builtin::ColMerge => "collections.merge",
            Builtin::ColSetUnion => "collections.set_union",
            Builtin::ColSetIntersect => "collections.set_intersect",
            Builtin::ColSetDiff => "collections.set_diff",
            Builtin::TestAssert => "testing.assert",
            Builtin::TestAssertEq => "testing.assert_eq",
            Builtin::TestAssertNe => "testing.assert_ne",
            Builtin::TestAssertContains => "testing.assert_contains",
            Builtin::TestFail => "testing.fail",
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
            Builtin::ReadFile,
            Builtin::WriteFile,
            Builtin::FileExists,
            Builtin::Args,
            Builtin::EnvGet,
            Builtin::EnvRequire,
            Builtin::EnvLoad,
            Builtin::Slice,
            Builtin::Trim,
            Builtin::Upper,
            Builtin::Lower,
            Builtin::Replace,
            Builtin::IsInstance,
            Builtin::Items,
            Builtin::Enumerate,
            Builtin::Tuple,
            Builtin::List,
            Builtin::JsonParse,
            Builtin::JsonStringify,
            Builtin::Cwd,
            Builtin::ListDir,
            Builtin::MakeDir,
            Builtin::DeleteFile,
            Builtin::TimeMs,
            Builtin::Sleep,
            Builtin::Shell,
            Builtin::HttpServe,
            Builtin::NativeModule,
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

#[derive(Clone)]
pub struct ClassValue {
    pub name: String,
    pub superclass: Option<Rc<ClassValue>>,
    pub methods: HashMap<String, Value>,
}

impl ClassValue {
    pub fn find_method(&self, name: &str) -> Option<Value> {
        if let Some(m) = self.methods.get(name) {
            return Some(m.clone());
        }
        if let Some(parent) = &self.superclass {
            return parent.find_method(name);
        }
        None
    }

    pub fn is_subclass_of(&self, target: &Rc<ClassValue>) -> bool {
        if std::ptr::eq(self, target.as_ref()) {
            return true;
        }
        if let Some(parent) = &self.superclass {
            return parent.is_subclass_of(target);
        }
        false
    }
}

impl fmt::Debug for ClassValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<class {}>", self.name)
    }
}

impl PartialEq for ClassValue {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone)]
pub struct InstanceValue {
    pub class: Rc<ClassValue>,
    pub fields: RefCell<HashMap<String, Value>>,
}

impl InstanceValue {
    pub fn new(class: Rc<ClassValue>) -> Self {
        Self {
            class,
            fields: RefCell::new(HashMap::new()),
        }
    }
}

impl fmt::Debug for InstanceValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} instance>", self.class.name)
    }
}

impl PartialEq for InstanceValue {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone)]
pub struct BoundMethodValue {
    pub receiver: Rc<InstanceValue>,
    pub method: Value,
    pub name: String,
}

impl fmt::Debug for BoundMethodValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "<bound method {}.{}>",
            self.receiver.class.name, self.name
        )
    }
}

impl PartialEq for BoundMethodValue {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.receiver, &other.receiver) && self.method == other.method
    }
}

#[derive(Clone)]
pub struct ModuleValue {
    pub name: String,
    pub exports: HashMap<String, Value>,
}

impl fmt::Debug for ModuleValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<module {}>", self.name)
    }
}

impl PartialEq for ModuleValue {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone)]
pub struct NativeBoundMethodValue {
    pub receiver: Value,
    pub builtin: Builtin,
    pub name: String,
}

impl fmt::Debug for NativeBoundMethodValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<native method {}>", self.name)
    }
}

impl PartialEq for NativeBoundMethodValue {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Debug, Clone)]
pub enum Value {
    Number(f64),
    String(String),
    Bool(bool),
    Null,
    List(Rc<RefCell<Vec<Value>>>),
    Tuple(Rc<Vec<Value>>),
    Dict(Rc<RefCell<Vec<(String, Value)>>>),
    Function(Rc<FunctionValue>),
    Closure(Rc<ClosureValue>),
    Class(Rc<ClassValue>),
    Instance(Rc<InstanceValue>),
    BoundMethod(Rc<BoundMethodValue>),
    NativeBoundMethod(Rc<NativeBoundMethodValue>),
    Module(Rc<ModuleValue>),
    Database(Rc<DatabaseHandle>),
    HttpServer(Rc<HttpServerHandle>),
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
            (Value::Tuple(a), Value::Tuple(b)) => Rc::ptr_eq(a, b) || *a == *b,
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
            (Value::Class(a), Value::Class(b)) => Rc::ptr_eq(a, b),
            (Value::Instance(a), Value::Instance(b)) => Rc::ptr_eq(a, b),
            (Value::BoundMethod(a), Value::BoundMethod(b)) => a == b,
            (Value::NativeBoundMethod(a), Value::NativeBoundMethod(b)) => Rc::ptr_eq(a, b),
            (Value::Module(a), Value::Module(b)) => Rc::ptr_eq(a, b),
            (Value::Database(a), Value::Database(b)) => Rc::ptr_eq(a, b),
            (Value::HttpServer(a), Value::HttpServer(b)) => Rc::ptr_eq(a, b),
            (Value::Builtin(a), Value::Builtin(b)) => a == b,
            _ => false,
        }
    }
}

impl Value {
    pub fn new_list(items: Vec<Value>) -> Self {
        Value::List(Rc::new(RefCell::new(items)))
    }

    pub fn new_tuple(items: Vec<Value>) -> Self {
        Value::Tuple(Rc::new(items))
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

    pub fn new_class(class: ClassValue) -> Self {
        Value::Class(Rc::new(class))
    }

    pub fn new_instance(class: Rc<ClassValue>) -> Self {
        Value::Instance(Rc::new(InstanceValue::new(class)))
    }

    pub fn new_bound_method(receiver: Rc<InstanceValue>, method: Value, name: String) -> Self {
        Value::BoundMethod(Rc::new(BoundMethodValue {
            receiver,
            method,
            name,
        }))
    }

    pub fn new_module(name: String, exports: HashMap<String, Value>) -> Self {
        Value::Module(Rc::new(ModuleValue { name, exports }))
    }

    pub fn new_database(handle: DatabaseHandle) -> Self {
        Value::Database(Rc::new(handle))
    }

    pub fn new_http_server(handle: HttpServerHandle) -> Self {
        Value::HttpServer(Rc::new(handle))
    }

    pub fn new_native_bound_method(
        receiver: Value,
        builtin: Builtin,
        name: impl Into<String>,
    ) -> Self {
        Value::NativeBoundMethod(Rc::new(NativeBoundMethodValue {
            receiver,
            builtin,
            name: name.into(),
        }))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Number(_) => "Number",
            Value::String(_) => "String",
            Value::Bool(_) => "Boolean",
            Value::Null => "Null",
            Value::List(_) => "List",
            Value::Tuple(_) => "Tuple",
            Value::Dict(_) => "Dict",
            Value::Function(_) | Value::Closure(_) => "Function",
            Value::Class(_) => "Class",
            Value::Instance(_) => "Instance",
            Value::BoundMethod(_) | Value::NativeBoundMethod(_) => "BoundMethod",
            Value::Module(_) => "Module",
            Value::Database(_) => "Database",
            Value::HttpServer(_) => "HttpServer",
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
            Value::Tuple(items) => !items.is_empty(),
            Value::Dict(entries) => !entries.borrow().is_empty(),
            Value::Database(db) => db.is_open(),
            Value::Function(_)
            | Value::Closure(_)
            | Value::Class(_)
            | Value::Instance(_)
            | Value::BoundMethod(_)
            | Value::NativeBoundMethod(_)
            | Value::Module(_)
            | Value::HttpServer(_)
            | Value::Builtin(_) => true,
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
            Value::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(Value::format_repr).collect();
                if parts.len() == 1 {
                    write!(f, "({},)", parts[0])
                } else {
                    write!(f, "({})", parts.join(", "))
                }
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
            Value::Class(class) => write!(f, "<class {}>", class.name),
            Value::Instance(inst) => write!(f, "<{} instance>", inst.class.name),
            Value::BoundMethod(bm) => {
                write!(f, "<bound method {}.{}>", bm.receiver.class.name, bm.name)
            }
            Value::NativeBoundMethod(nbm) => write!(f, "<native method {}>", nbm.name),
            Value::Module(m) => write!(f, "<module {}>", m.name),
            Value::Database(db) => {
                let state = if db.is_open() { "open" } else { "closed" };
                write!(f, "<database sqlite:{} ({})>", db.path, state)
            }
            Value::HttpServer(server) => {
                write!(f, "<http.Server ({} route(s))>", server.route_count())
            }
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
        assert_eq!(Value::Number(2.75).to_string(), "2.75");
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
