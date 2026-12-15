use std::fmt;
use std::rc::Rc;

pub const LBC_MAGIC: &[u8; 4] = b"LKBC";
pub const LBC_FORMAT_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: u32,
    pub column: u32,
}

impl Span {
    pub fn new(line: usize, column: usize) -> Self {
        Self {
            line: line as u32,
            column: column as u32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpvalueDesc {
    pub is_local: bool,
    pub index: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Constant {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Function(Rc<FunctionChunk>),
}

impl fmt::Display for Constant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Constant::Null => write!(f, "null"),
            Constant::Bool(b) => write!(f, "{}", b),
            Constant::Number(n) => {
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
            Constant::String(s) => write!(f, "{:?}", s),
            Constant::Function(chunk) => write!(f, "<fn {}/{}>", chunk.name, chunk.arity),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    // Constants & stack
    LoadConst(u16),
    LoadNull,
    LoadTrue,
    LoadFalse,
    Pop,
    PopN(u16),
    Dup,
    Dup2,

    // Variables & closures
    LoadLocal(u16),
    StoreLocal(u16),
    LoadUpvalue(u16),
    StoreUpvalue(u16),
    CloseUpvalue,
    DefineGlobal(u16),
    LoadGlobal(u16),
    StoreGlobal(u16),

    // Arithmetic & unary
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Negate,
    Not,
    AddLocal(u16),
    AddLocalConst { slot: u16, const_idx: u16 },
    SubLocal(u16),
    LoadLocalSubConst { slot: u16, const_idx: u16 },

    // Comparison & membership
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    In,

    // Containers, indexing & properties
    BuildList(u16),
    BuildDict(u16),
    GetIndex,
    SetIndex,
    GetProp(u16),
    SetProp(u16),
    BuildTuple(u16),
    Unpack(u16),

    // Control flow & iteration
    Jump(u32),
    JumpIfFalse(u32),
    JumpIfFalsePeek(u32),
    JumpIfTruePeek(u32),
    MakeIter,
    IterNext {
        list_slot: u16,
        idx_slot: u16,
        exit_target: u32,
    },

    // Functions, classes & calls
    Closure(u16),
    Call(u16),
    Return,
    BuildClass {
        name_idx: u16,
        method_count: u16,
        has_super: bool,
    },
    GetSuper(u16),
    BuildModule {
        name_idx: u16,
        export_count: u16,
    },
    InvokeMethod {
        name_idx: u16,
        argc: u16,
    },

    // Error handling & I/O
    PushTry(u32),
    PopTry,
    Print,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionChunk {
    pub name: String,
    pub arity: u16,
    pub max_locals: u16,
    pub upvalues: Vec<UpvalueDesc>,
    pub constants: Vec<Constant>,
    pub instructions: Vec<Instruction>,
    pub spans: Vec<Span>,
}

impl FunctionChunk {
    pub fn new(name: impl Into<String>, arity: u16) -> Self {
        Self {
            name: name.into(),
            arity,
            max_locals: arity,
            upvalues: Vec::new(),
            constants: Vec::new(),
            instructions: Vec::new(),
            spans: Vec::new(),
        }
    }

    pub fn add_constant(&mut self, value: Constant) -> u16 {
        if let Some(pos) = self.constants.iter().position(|c| c == &value) {
            return pos as u16;
        }
        let idx = self.constants.len() as u16;
        self.constants.push(value);
        idx
    }

    pub fn emit(&mut self, instruction: Instruction, span: Span) -> usize {
        let offset = self.instructions.len();
        self.instructions.push(instruction);
        self.spans.push(span);
        offset
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BytecodeModule {
    pub version: u16,
    pub optimized: bool,
    pub main: FunctionChunk,
}

impl BytecodeModule {
    pub fn new(main: FunctionChunk, optimized: bool) -> Self {
        Self {
            version: LBC_FORMAT_VERSION,
            optimized,
            main,
        }
    }

    pub fn validate(&self) -> Result<(), BytecodeError> {
        if self.version != LBC_FORMAT_VERSION {
            return Err(BytecodeError::UnsupportedVersion(self.version));
        }
        validate_chunk(&self.main)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(LBC_MAGIC);
        out.extend_from_slice(&self.version.to_le_bytes());
        out.push(if self.optimized { 1 } else { 0 });
        encode_chunk(&self.main, &mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, BytecodeError> {
        let mut cursor = ByteReader::new(bytes);
        let magic = cursor.read_exact(4)?;
        if magic != LBC_MAGIC {
            return Err(BytecodeError::InvalidMagic);
        }
        let version = cursor.read_u16()?;
        if version != LBC_FORMAT_VERSION {
            return Err(BytecodeError::UnsupportedVersion(version));
        }
        let flags = cursor.read_u8()?;
        let optimized = match flags {
            0 => false,
            1 => true,
            other => {
                return Err(BytecodeError::CorruptData(format!(
                    "Invalid module flags byte: {}",
                    other
                )))
            }
        };
        let main = decode_chunk(&mut cursor)?;
        if !cursor.is_at_end() {
            return Err(BytecodeError::CorruptData(format!(
                "Trailing {} byte(s) after bytecode payload.",
                cursor.remaining()
            )));
        }
        let module = Self {
            version,
            optimized,
            main,
        };
        module.validate()?;
        Ok(module)
    }

    pub fn disassemble(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "; Likha Bytecode (.lbc) v{} [{}]\n",
            self.version,
            if self.optimized { "release" } else { "debug" }
        ));
        disassemble_chunk(&self.main, &mut out);
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BytecodeError {
    InvalidMagic,
    UnsupportedVersion(u16),
    UnexpectedEof,
    CorruptData(String),
    ValidationError(String),
}

impl fmt::Display for BytecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BytecodeError::InvalidMagic => {
                write!(f, "Invalid .lbc file: missing LKBC magic header.")
            }
            BytecodeError::UnsupportedVersion(v) => write!(
                f,
                "Unsupported .lbc bytecode version {} (expected {}).",
                v, LBC_FORMAT_VERSION
            ),
            BytecodeError::UnexpectedEof => {
                write!(f, "Corrupt .lbc file: unexpected end of bytecode stream.")
            }
            BytecodeError::CorruptData(msg) => write!(f, "Corrupt .lbc file: {}", msg),
            BytecodeError::ValidationError(msg) => write!(f, "Bytecode validation error: {}", msg),
        }
    }
}

fn validate_chunk(chunk: &FunctionChunk) -> Result<(), BytecodeError> {
    if chunk.instructions.len() != chunk.spans.len() {
        return Err(BytecodeError::ValidationError(format!(
            "Chunk '{}' has {} instructions but {} source spans.",
            chunk.name,
            chunk.instructions.len(),
            chunk.spans.len()
        )));
    }

    let inst_len = chunk.instructions.len() as u32;
    let const_len = chunk.constants.len();

    for (offset, inst) in chunk.instructions.iter().enumerate() {
        match *inst {
            Instruction::LoadConst(idx)
            | Instruction::AddLocalConst { const_idx: idx, .. }
            | Instruction::LoadLocalSubConst { const_idx: idx, .. } => {
                if (idx as usize) >= const_len {
                    return Err(BytecodeError::ValidationError(format!(
                        "Chunk '{}' offset {}: constant index {} out of bounds (pool size {}).",
                        chunk.name, offset, idx, const_len
                    )));
                }
            }
            Instruction::DefineGlobal(idx)
            | Instruction::LoadGlobal(idx)
            | Instruction::StoreGlobal(idx)
            | Instruction::GetProp(idx)
            | Instruction::SetProp(idx)
            | Instruction::GetSuper(idx)
            | Instruction::BuildClass { name_idx: idx, .. }
            | Instruction::BuildModule { name_idx: idx, .. }
            | Instruction::InvokeMethod { name_idx: idx, .. } => match chunk.constants.get(idx as usize) {
                Some(Constant::String(_)) => {}
                _ => {
                    return Err(BytecodeError::ValidationError(format!(
                        "Chunk '{}' offset {}: name constant {} is not a String.",
                        chunk.name, offset, idx
                    )))
                }
            },
            Instruction::Closure(idx) => match chunk.constants.get(idx as usize) {
                Some(Constant::Function(_)) => {}
                _ => {
                    return Err(BytecodeError::ValidationError(format!(
                        "Chunk '{}' offset {}: closure constant {} is not a Function.",
                        chunk.name, offset, idx
                    )))
                }
            },
            Instruction::LoadUpvalue(idx) | Instruction::StoreUpvalue(idx) => {
                if (idx as usize) >= chunk.upvalues.len() {
                    return Err(BytecodeError::ValidationError(format!(
                        "Chunk '{}' offset {}: upvalue index {} out of bounds ({}).",
                        chunk.name,
                        offset,
                        idx,
                        chunk.upvalues.len()
                    )));
                }
            }
            Instruction::Jump(target)
            | Instruction::JumpIfFalse(target)
            | Instruction::JumpIfFalsePeek(target)
            | Instruction::JumpIfTruePeek(target)
            | Instruction::PushTry(target)
            | Instruction::IterNext {
                exit_target: target,
                ..
            } => {
                if target >= inst_len {
                    return Err(BytecodeError::ValidationError(format!(
                        "Chunk '{}' offset {}: jump target {} out of bounds (chunk len {}).",
                        chunk.name, offset, target, inst_len
                    )));
                }
            }
            _ => {}
        }
    }

    for constant in &chunk.constants {
        if let Constant::Function(nested) = constant {
            validate_chunk(nested)?;
        }
    }

    Ok(())
}

// --- Binary encoding (.lbc) ---

fn encode_string(s: &str, out: &mut Vec<u8>) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn encode_chunk(chunk: &FunctionChunk, out: &mut Vec<u8>) {
    encode_string(&chunk.name, out);
    out.extend_from_slice(&chunk.arity.to_le_bytes());
    out.extend_from_slice(&chunk.max_locals.to_le_bytes());

    out.extend_from_slice(&(chunk.upvalues.len() as u16).to_le_bytes());
    for uv in &chunk.upvalues {
        out.push(if uv.is_local { 1 } else { 0 });
        out.extend_from_slice(&uv.index.to_le_bytes());
    }

    out.extend_from_slice(&(chunk.constants.len() as u16).to_le_bytes());
    for constant in &chunk.constants {
        match constant {
            Constant::Null => out.push(0),
            Constant::Bool(b) => {
                out.push(1);
                out.push(if *b { 1 } else { 0 });
            }
            Constant::Number(n) => {
                out.push(2);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Constant::String(s) => {
                out.push(3);
                encode_string(s, out);
            }
            Constant::Function(nested) => {
                out.push(4);
                encode_chunk(nested, out);
            }
        }
    }

    out.extend_from_slice(&(chunk.instructions.len() as u32).to_le_bytes());
    for inst in &chunk.instructions {
        encode_instruction(*inst, out);
    }

    out.extend_from_slice(&(chunk.spans.len() as u32).to_le_bytes());
    for span in &chunk.spans {
        out.extend_from_slice(&span.line.to_le_bytes());
        out.extend_from_slice(&span.column.to_le_bytes());
    }
}

fn encode_instruction(inst: Instruction, out: &mut Vec<u8>) {
    match inst {
        Instruction::LoadConst(i) => {
            out.push(0x01);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::LoadNull => out.push(0x02),
        Instruction::LoadTrue => out.push(0x03),
        Instruction::LoadFalse => out.push(0x04),
        Instruction::Pop => out.push(0x05),
        Instruction::PopN(n) => {
            out.push(0x06);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Instruction::Dup => out.push(0x07),
        Instruction::Dup2 => out.push(0x08),
        Instruction::LoadLocal(i) => {
            out.push(0x10);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::StoreLocal(i) => {
            out.push(0x11);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::LoadUpvalue(i) => {
            out.push(0x12);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::StoreUpvalue(i) => {
            out.push(0x13);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::CloseUpvalue => out.push(0x14),
        Instruction::DefineGlobal(i) => {
            out.push(0x15);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::LoadGlobal(i) => {
            out.push(0x16);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::StoreGlobal(i) => {
            out.push(0x17);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::Add => out.push(0x20),
        Instruction::Sub => out.push(0x21),
        Instruction::Mul => out.push(0x22),
        Instruction::Div => out.push(0x23),
        Instruction::Mod => out.push(0x24),
        Instruction::Negate => out.push(0x25),
        Instruction::Not => out.push(0x26),
        Instruction::AddLocal(slot) => {
            out.push(0x27);
            out.extend_from_slice(&slot.to_le_bytes());
        }
        Instruction::AddLocalConst { slot, const_idx } => {
            out.push(0x28);
            out.extend_from_slice(&slot.to_le_bytes());
            out.extend_from_slice(&const_idx.to_le_bytes());
        }
        Instruction::SubLocal(slot) => {
            out.push(0x29);
            out.extend_from_slice(&slot.to_le_bytes());
        }
        Instruction::LoadLocalSubConst { slot, const_idx } => {
            out.push(0x2A);
            out.extend_from_slice(&slot.to_le_bytes());
            out.extend_from_slice(&const_idx.to_le_bytes());
        }
        Instruction::Equal => out.push(0x30),
        Instruction::NotEqual => out.push(0x31),
        Instruction::Less => out.push(0x32),
        Instruction::LessEqual => out.push(0x33),
        Instruction::Greater => out.push(0x34),
        Instruction::GreaterEqual => out.push(0x35),
        Instruction::In => out.push(0x36),
        Instruction::BuildList(n) => {
            out.push(0x40);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Instruction::BuildDict(n) => {
            out.push(0x41);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Instruction::GetIndex => out.push(0x42),
        Instruction::SetIndex => out.push(0x43),
        Instruction::GetProp(i) => {
            out.push(0x44);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::SetProp(i) => {
            out.push(0x45);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::BuildTuple(n) => {
            out.push(0x46);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Instruction::Unpack(n) => {
            out.push(0x47);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Instruction::Jump(t) => {
            out.push(0x50);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Instruction::JumpIfFalse(t) => {
            out.push(0x51);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Instruction::JumpIfFalsePeek(t) => {
            out.push(0x52);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Instruction::JumpIfTruePeek(t) => {
            out.push(0x53);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Instruction::MakeIter => out.push(0x54),
        Instruction::IterNext {
            list_slot,
            idx_slot,
            exit_target,
        } => {
            out.push(0x55);
            out.extend_from_slice(&list_slot.to_le_bytes());
            out.extend_from_slice(&idx_slot.to_le_bytes());
            out.extend_from_slice(&exit_target.to_le_bytes());
        }
        Instruction::Closure(i) => {
            out.push(0x60);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::Call(argc) => {
            out.push(0x61);
            out.extend_from_slice(&argc.to_le_bytes());
        }
        Instruction::Return => out.push(0x62),
        Instruction::BuildClass {
            name_idx,
            method_count,
            has_super,
        } => {
            out.push(0x63);
            out.extend_from_slice(&name_idx.to_le_bytes());
            out.extend_from_slice(&method_count.to_le_bytes());
            out.push(if has_super { 1 } else { 0 });
        }
        Instruction::GetSuper(i) => {
            out.push(0x64);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Instruction::BuildModule {
            name_idx,
            export_count,
        } => {
            out.push(0x65);
            out.extend_from_slice(&name_idx.to_le_bytes());
            out.extend_from_slice(&export_count.to_le_bytes());
        }
        Instruction::InvokeMethod { name_idx, argc } => {
            out.push(0x66);
            out.extend_from_slice(&name_idx.to_le_bytes());
            out.extend_from_slice(&argc.to_le_bytes());
        }
        Instruction::PushTry(t) => {
            out.push(0x70);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Instruction::PopTry => out.push(0x71),
        Instruction::Print => out.push(0x72),
    }
}

struct ByteReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_at_end(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], BytecodeError> {
        if self.pos + n > self.bytes.len() {
            return Err(BytecodeError::UnexpectedEof);
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, BytecodeError> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, BytecodeError> {
        let b = self.read_exact(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, BytecodeError> {
        let b = self.read_exact(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, BytecodeError> {
        let b = self.read_exact(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string(&mut self) -> Result<String, BytecodeError> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_string)
            .map_err(|_| BytecodeError::CorruptData("Invalid UTF-8 string in constant pool.".into()))
    }
}

fn decode_chunk(reader: &mut ByteReader<'_>) -> Result<FunctionChunk, BytecodeError> {
    let name = reader.read_string()?;
    let arity = reader.read_u16()?;
    let max_locals = reader.read_u16()?;

    let uv_len = reader.read_u16()? as usize;
    let mut upvalues = Vec::with_capacity(uv_len);
    for _ in 0..uv_len {
        let is_local = match reader.read_u8()? {
            0 => false,
            1 => true,
            other => {
                return Err(BytecodeError::CorruptData(format!(
                    "Invalid upvalue flag: {}",
                    other
                )))
            }
        };
        let index = reader.read_u16()?;
        upvalues.push(UpvalueDesc { is_local, index });
    }

    let const_len = reader.read_u16()? as usize;
    let mut constants = Vec::with_capacity(const_len);
    for _ in 0..const_len {
        let tag = reader.read_u8()?;
        let constant = match tag {
            0 => Constant::Null,
            1 => Constant::Bool(reader.read_u8()? != 0),
            2 => Constant::Number(reader.read_f64()?),
            3 => Constant::String(reader.read_string()?),
            4 => Constant::Function(Rc::new(decode_chunk(reader)?)),
            other => {
                return Err(BytecodeError::CorruptData(format!(
                    "Unknown constant tag: {}",
                    other
                )))
            }
        };
        constants.push(constant);
    }

    let inst_len = reader.read_u32()? as usize;
    let mut instructions = Vec::with_capacity(inst_len);
    for _ in 0..inst_len {
        instructions.push(decode_instruction(reader)?);
    }

    let span_len = reader.read_u32()? as usize;
    let mut spans = Vec::with_capacity(span_len);
    for _ in 0..span_len {
        let line = reader.read_u32()?;
        let column = reader.read_u32()?;
        spans.push(Span { line, column });
    }

    Ok(FunctionChunk {
        name,
        arity,
        max_locals,
        upvalues,
        constants,
        instructions,
        spans,
    })
}

fn decode_instruction(reader: &mut ByteReader<'_>) -> Result<Instruction, BytecodeError> {
    let op = reader.read_u8()?;
    let inst = match op {
        0x01 => Instruction::LoadConst(reader.read_u16()?),
        0x02 => Instruction::LoadNull,
        0x03 => Instruction::LoadTrue,
        0x04 => Instruction::LoadFalse,
        0x05 => Instruction::Pop,
        0x06 => Instruction::PopN(reader.read_u16()?),
        0x07 => Instruction::Dup,
        0x08 => Instruction::Dup2,
        0x10 => Instruction::LoadLocal(reader.read_u16()?),
        0x11 => Instruction::StoreLocal(reader.read_u16()?),
        0x12 => Instruction::LoadUpvalue(reader.read_u16()?),
        0x13 => Instruction::StoreUpvalue(reader.read_u16()?),
        0x14 => Instruction::CloseUpvalue,
        0x15 => Instruction::DefineGlobal(reader.read_u16()?),
        0x16 => Instruction::LoadGlobal(reader.read_u16()?),
        0x17 => Instruction::StoreGlobal(reader.read_u16()?),
        0x20 => Instruction::Add,
        0x21 => Instruction::Sub,
        0x22 => Instruction::Mul,
        0x23 => Instruction::Div,
        0x24 => Instruction::Mod,
        0x25 => Instruction::Negate,
        0x26 => Instruction::Not,
        0x27 => Instruction::AddLocal(reader.read_u16()?),
        0x28 => Instruction::AddLocalConst {
            slot: reader.read_u16()?,
            const_idx: reader.read_u16()?,
        },
        0x29 => Instruction::SubLocal(reader.read_u16()?),
        0x2A => Instruction::LoadLocalSubConst {
            slot: reader.read_u16()?,
            const_idx: reader.read_u16()?,
        },
        0x30 => Instruction::Equal,
        0x31 => Instruction::NotEqual,
        0x32 => Instruction::Less,
        0x33 => Instruction::LessEqual,
        0x34 => Instruction::Greater,
        0x35 => Instruction::GreaterEqual,
        0x36 => Instruction::In,
        0x40 => Instruction::BuildList(reader.read_u16()?),
        0x41 => Instruction::BuildDict(reader.read_u16()?),
        0x42 => Instruction::GetIndex,
        0x43 => Instruction::SetIndex,
        0x44 => Instruction::GetProp(reader.read_u16()?),
        0x45 => Instruction::SetProp(reader.read_u16()?),
        0x46 => Instruction::BuildTuple(reader.read_u16()?),
        0x47 => Instruction::Unpack(reader.read_u16()?),
        0x50 => Instruction::Jump(reader.read_u32()?),
        0x51 => Instruction::JumpIfFalse(reader.read_u32()?),
        0x52 => Instruction::JumpIfFalsePeek(reader.read_u32()?),
        0x53 => Instruction::JumpIfTruePeek(reader.read_u32()?),
        0x54 => Instruction::MakeIter,
        0x55 => Instruction::IterNext {
            list_slot: reader.read_u16()?,
            idx_slot: reader.read_u16()?,
            exit_target: reader.read_u32()?,
        },
        0x60 => Instruction::Closure(reader.read_u16()?),
        0x61 => Instruction::Call(reader.read_u16()?),
        0x62 => Instruction::Return,
        0x63 => {
            let name_idx = reader.read_u16()?;
            let method_count = reader.read_u16()?;
            let has_super = match reader.read_u8()? {
                0 => false,
                1 => true,
                other => {
                    return Err(BytecodeError::CorruptData(format!(
                        "Invalid BuildClass has_super flag: {}",
                        other
                    )))
                }
            };
            Instruction::BuildClass {
                name_idx,
                method_count,
                has_super,
            }
        }
        0x64 => Instruction::GetSuper(reader.read_u16()?),
        0x65 => Instruction::BuildModule {
            name_idx: reader.read_u16()?,
            export_count: reader.read_u16()?,
        },
        0x66 => Instruction::InvokeMethod {
            name_idx: reader.read_u16()?,
            argc: reader.read_u16()?,
        },
        0x70 => Instruction::PushTry(reader.read_u32()?),
        0x71 => Instruction::PopTry,
        0x72 => Instruction::Print,
        other => {
            return Err(BytecodeError::CorruptData(format!(
                "Unknown opcode byte: 0x{:02X}",
                other
            )))
        }
    };
    Ok(inst)
}

// --- Human-readable disassembler ---

fn disassemble_chunk(chunk: &FunctionChunk, out: &mut String) {
    out.push_str(&format!(
        "\n== {} (arity: {}, locals: {}, upvalues: {}) ==\n",
        chunk.name,
        chunk.arity,
        chunk.max_locals,
        chunk.upvalues.len()
    ));

    if !chunk.upvalues.is_empty() {
        out.push_str("  upvalues:\n");
        for (i, uv) in chunk.upvalues.iter().enumerate() {
            let kind = if uv.is_local { "local" } else { "upvalue" };
            out.push_str(&format!("    [{}] {} {}\n", i, kind, uv.index));
        }
    }

    if !chunk.constants.is_empty() {
        out.push_str("  constants:\n");
        for (i, c) in chunk.constants.iter().enumerate() {
            out.push_str(&format!("    [{}] {}\n", i, c));
        }
    }

    out.push_str("  code:\n");
    for (offset, inst) in chunk.instructions.iter().enumerate() {
        let span = chunk.spans.get(offset).copied().unwrap_or(Span {
            line: 0,
            column: 0,
        });
        let detail = format_instruction(*inst, &chunk.constants);
        out.push_str(&format!(
            "    {:04}  {:>4}:{:<3}  {}\n",
            offset, span.line, span.column, detail
        ));
    }

    for constant in &chunk.constants {
        if let Constant::Function(nested) = constant {
            disassemble_chunk(nested, out);
        }
    }
}

fn format_instruction(inst: Instruction, constants: &[Constant]) -> String {
    let const_label = |idx: u16| -> String {
        constants
            .get(idx as usize)
            .map(|c| format!("{} ({})", idx, c))
            .unwrap_or_else(|| format!("{} (<invalid>)", idx))
    };

    match inst {
        Instruction::LoadConst(i) => format!("LOAD_CONST       {}", const_label(i)),
        Instruction::LoadNull => "LOAD_NULL".to_string(),
        Instruction::LoadTrue => "LOAD_TRUE".to_string(),
        Instruction::LoadFalse => "LOAD_FALSE".to_string(),
        Instruction::Pop => "POP".to_string(),
        Instruction::PopN(n) => format!("POP_N            {}", n),
        Instruction::Dup => "DUP".to_string(),
        Instruction::Dup2 => "DUP2".to_string(),
        Instruction::LoadLocal(i) => format!("LOAD_LOCAL       {}", i),
        Instruction::StoreLocal(i) => format!("STORE_LOCAL      {}", i),
        Instruction::LoadUpvalue(i) => format!("LOAD_UPVALUE     {}", i),
        Instruction::StoreUpvalue(i) => format!("STORE_UPVALUE    {}", i),
        Instruction::CloseUpvalue => "CLOSE_UPVALUE".to_string(),
        Instruction::DefineGlobal(i) => format!("DEFINE_GLOBAL    {}", const_label(i)),
        Instruction::LoadGlobal(i) => format!("LOAD_GLOBAL      {}", const_label(i)),
        Instruction::StoreGlobal(i) => format!("STORE_GLOBAL     {}", const_label(i)),
        Instruction::Add => "ADD".to_string(),
        Instruction::Sub => "SUB".to_string(),
        Instruction::Mul => "MUL".to_string(),
        Instruction::Div => "DIV".to_string(),
        Instruction::Mod => "MOD".to_string(),
        Instruction::Negate => "NEGATE".to_string(),
        Instruction::Not => "NOT".to_string(),
        Instruction::AddLocal(slot) => format!("ADD_LOCAL        {}", slot),
        Instruction::AddLocalConst { slot, const_idx } => {
            format!("ADD_LOCAL_CONST  {}, {}", slot, const_label(const_idx))
        }
        Instruction::SubLocal(slot) => format!("SUB_LOCAL        {}", slot),
        Instruction::LoadLocalSubConst { slot, const_idx } => {
            format!("LOCAL_SUB_CONST  {}, {}", slot, const_label(const_idx))
        }
        Instruction::Equal => "EQUAL".to_string(),
        Instruction::NotEqual => "NOT_EQUAL".to_string(),
        Instruction::Less => "LESS".to_string(),
        Instruction::LessEqual => "LESS_EQUAL".to_string(),
        Instruction::Greater => "GREATER".to_string(),
        Instruction::GreaterEqual => "GREATER_EQUAL".to_string(),
        Instruction::In => "IN".to_string(),
        Instruction::BuildList(n) => format!("BUILD_LIST       {}", n),
        Instruction::BuildDict(n) => format!("BUILD_DICT       {}", n),
        Instruction::GetIndex => "GET_INDEX".to_string(),
        Instruction::SetIndex => "SET_INDEX".to_string(),
        Instruction::GetProp(i) => format!("GET_PROP         {}", const_label(i)),
        Instruction::SetProp(i) => format!("SET_PROP         {}", const_label(i)),
        Instruction::BuildTuple(n) => format!("BUILD_TUPLE      {}", n),
        Instruction::Unpack(n) => format!("UNPACK           {}", n),
        Instruction::Jump(t) => format!("JUMP             -> {:04}", t),
        Instruction::JumpIfFalse(t) => format!("JUMP_IF_FALSE    -> {:04}", t),
        Instruction::JumpIfFalsePeek(t) => format!("JUMP_FALSE_PEEK  -> {:04}", t),
        Instruction::JumpIfTruePeek(t) => format!("JUMP_TRUE_PEEK   -> {:04}", t),
        Instruction::MakeIter => "MAKE_ITER".to_string(),
        Instruction::IterNext {
            list_slot,
            idx_slot,
            exit_target,
        } => format!(
            "ITER_NEXT        list={}, idx={} -> {:04}",
            list_slot, idx_slot, exit_target
        ),
        Instruction::Closure(i) => format!("CLOSURE          {}", const_label(i)),
        Instruction::Call(argc) => format!("CALL             {}", argc),
        Instruction::Return => "RETURN".to_string(),
        Instruction::BuildClass {
            name_idx,
            method_count,
            has_super,
        } => format!(
            "BUILD_CLASS      {} (methods={}, super={})",
            const_label(name_idx),
            method_count,
            has_super
        ),
        Instruction::GetSuper(i) => format!("GET_SUPER        {}", const_label(i)),
        Instruction::BuildModule {
            name_idx,
            export_count,
        } => format!(
            "BUILD_MODULE     {} (exports={})",
            const_label(name_idx),
            export_count
        ),
        Instruction::InvokeMethod { name_idx, argc } => format!(
            "INVOKE_METHOD    {} (argc={})",
            const_label(name_idx),
            argc
        ),
        Instruction::PushTry(t) => format!("PUSH_TRY         -> {:04}", t),
        Instruction::PopTry => "POP_TRY".to_string(),
        Instruction::Print => "PRINT".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_decodes_and_validates_lbc_round_trip() {
        let mut main = FunctionChunk::new("<main>", 0);
        let c0 = main.add_constant(Constant::Number(42.0));
        let name = main.add_constant(Constant::String("x".into()));
        main.emit(Instruction::LoadConst(c0), Span::new(1, 9));
        main.emit(Instruction::DefineGlobal(name), Span::new(1, 1));
        main.emit(Instruction::LoadNull, Span::new(1, 1));
        main.emit(Instruction::Return, Span::new(1, 1));

        let module = BytecodeModule::new(main, false);
        let encoded = module.encode();
        assert_eq!(&encoded[..4], LBC_MAGIC);

        let decoded = BytecodeModule::decode(&encoded).expect("decode failed");
        assert_eq!(module, decoded);
        assert!(decoded.disassemble().contains("LOAD_CONST"));
    }

    #[test]
    fn rejects_invalid_magic_and_out_of_bounds_jumps() {
        assert_eq!(
            BytecodeModule::decode(b"NOPE1234"),
            Err(BytecodeError::InvalidMagic)
        );

        let mut bad = FunctionChunk::new("<bad>", 0);
        bad.emit(Instruction::Jump(99), Span::new(1, 1));
        let module = BytecodeModule::new(bad, false);
        assert!(matches!(
            module.validate(),
            Err(BytecodeError::ValidationError(_))
        ));
    }
}
