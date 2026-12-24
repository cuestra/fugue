//! Shared pure values, checked expressions and limits.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::ir::ast::{BinaryOp, UnaryOp};
use crate::ir::{AssetRef, Duration, Span, TypeSchema};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PureType {
    Unit,
    Bool,
    I64,
    F64,
    String,
    Duration,
    Asset(String),
    Record(String),
    Enum(String),
    List(Box<PureType>),
    Option(Box<PureType>),
    Result(Box<PureType>, Box<PureType>),
    Map(Box<PureType>),
}

impl PureType {
    pub fn to_schema(&self) -> TypeSchema {
        match self {
            PureType::Unit => TypeSchema::Unit,
            PureType::Bool => TypeSchema::Bool,
            PureType::I64 => TypeSchema::I64,
            PureType::F64 => TypeSchema::F64,
            PureType::String => TypeSchema::String,
            PureType::Duration => TypeSchema::Duration,
            PureType::Asset(kind) => TypeSchema::Asset(Box::new(TypeSchema::Named {
                path: kind.clone(),
                args: Vec::new(),
            })),
            PureType::Record(name) | PureType::Enum(name) => TypeSchema::Named {
                path: name.clone(),
                args: Vec::new(),
            },
            PureType::List(inner) => TypeSchema::Named {
                path: "List".to_owned(),
                args: vec![inner.to_schema()],
            },
            PureType::Option(inner) => TypeSchema::Option(Box::new(inner.to_schema())),
            PureType::Result(ok, err) => {
                TypeSchema::Result(Box::new(ok.to_schema()), Box::new(err.to_schema()))
            }
            PureType::Map(value) => TypeSchema::Named {
                path: "Map".to_owned(),
                args: vec![value.to_schema()],
            },
        }
    }

    pub fn name(&self) -> String {
        match self {
            PureType::Unit => "Unit".to_owned(),
            PureType::Bool => "Bool".to_owned(),
            PureType::I64 => "I64".to_owned(),
            PureType::F64 => "F64".to_owned(),
            PureType::String => "String".to_owned(),
            PureType::Asset(kind) => format!("Asset<{kind}>"),
            PureType::Duration => "Duration".to_owned(),
            PureType::Record(name) => name.clone(),
            PureType::Enum(name) => name.clone(),
            PureType::List(inner) => format!("List<{}>", inner.name()),
            PureType::Option(inner) => format!("Option<{}>", inner.name()),
            PureType::Result(ok, err) => format!("Result<{}, {}>", ok.name(), err.name()),
            PureType::Map(value) => format!("Map<{}>", value.name()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PureValue {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
    Asset(AssetRef),
    List(Vec<PureValue>),
    Option(Option<Box<PureValue>>),
    ResultOk(Box<PureValue>),
    ResultErr(Box<PureValue>),
    Map(BTreeMap<String, PureValue>),
    Record(BTreeMap<String, PureValue>),
    Enum {
        enum_name: String,
        variant: String,
        fields: BTreeMap<String, PureValue>,
    },
}

impl PureValue {
    pub fn value_type(&self) -> PureType {
        match self {
            PureValue::Unit => PureType::Unit,
            PureValue::Bool(_) => PureType::Bool,
            PureValue::I64(_) => PureType::I64,
            PureValue::F64(_) => PureType::F64,
            PureValue::String(_) => PureType::String,
            PureValue::Asset(a) => PureType::Asset(a.kind.clone()),
            PureValue::Duration(_) => PureType::Duration,
            PureValue::List(values) => PureType::List(Box::new(
                values
                    .first()
                    .map(PureValue::value_type)
                    .unwrap_or(PureType::Unit),
            )),
            PureValue::Option(Some(value)) => PureType::Option(Box::new(value.value_type())),
            PureValue::Option(None) => PureType::Option(Box::new(PureType::Unit)),
            PureValue::ResultOk(value) => {
                PureType::Result(Box::new(value.value_type()), Box::new(PureType::Unit))
            }
            PureValue::ResultErr(value) => {
                PureType::Result(Box::new(PureType::Unit), Box::new(value.value_type()))
            }
            PureValue::Map(values) => PureType::Map(Box::new(
                values
                    .values()
                    .next()
                    .map(PureValue::value_type)
                    .unwrap_or(PureType::Unit),
            )),
            PureValue::Record(_) => PureType::Record("<record>".to_owned()),
            PureValue::Enum { enum_name, .. } => PureType::Enum(enum_name.clone()),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PureValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PureValue::F64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_record(&self) -> Option<&BTreeMap<String, PureValue>> {
        match self {
            PureValue::Record(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[PureValue]> {
        match self {
            PureValue::List(values) => Some(values),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PureError {
    pub code: &'static str,
    pub message: String,
    pub function: Option<String>,
    pub span: Option<Span>,
}

impl std::fmt::Display for PureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        if let Some(function) = &self.function {
            write!(f, " in `{function}`")?;
        }
        if let Some(span) = self.span {
            write!(f, " at bytes {}..{}", span.start, span.end)?;
        }
        Ok(())
    }
}

impl std::error::Error for PureError {}

#[derive(Clone, Debug)]
pub struct EvalLimits {
    pub max_steps: usize,
    pub max_depth: usize,
    pub max_collection: usize,
    pub max_bytes: usize,
}

impl Default for EvalLimits {
    fn default() -> Self {
        Self {
            max_steps: 100_000,
            max_depth: 64,
            max_collection: 10_000,
            max_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PureCallTarget {
    Function(String),
    Builtin(&'static str),
    Native { name: String, version: String },
    Some,
    Ok,
    Err,
    NoneOption,
}

/// Exact signature of a native pure function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSignature {
    pub params: Vec<PureType>,
    pub return_type: PureType,
}

/// Graph-recorded requirement for one native pure implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeRequirement {
    pub name: String,
    pub version: String,
    pub signature: NativeSignature,
    pub interface_digest: u64,
    pub cost: u32,
    pub max_bytes: u32,
    pub max_collection: u32,
    pub reactive: bool,
}

impl NativeSignature {
    pub fn interface_digest(&self, name: &str, version: &str) -> u64 {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(version.as_bytes());
        bytes.push(0);
        for ty in &self.params {
            ty.encode_hash(&mut bytes);
            bytes.push(b',');
        }
        bytes.push(b'-');
        bytes.push(b'>');
        self.return_type.encode_hash(&mut bytes);
        let mut hash = 0xcbf29ce484222325u64;
        for byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }
}

impl PureType {
    fn encode_hash(&self, out: &mut Vec<u8>) {
        match self {
            PureType::Unit => out.extend_from_slice(b"unit"),
            PureType::Bool => out.extend_from_slice(b"bool"),
            PureType::I64 => out.extend_from_slice(b"i64"),
            PureType::F64 => out.extend_from_slice(b"f64"),
            PureType::String => out.extend_from_slice(b"string"),
            PureType::Duration => out.extend_from_slice(b"duration"),
            PureType::Asset(kind) => {
                out.extend_from_slice(b"asset:");
                out.extend_from_slice(kind.as_bytes());
            }
            PureType::Record(name) => {
                out.extend_from_slice(b"record:");
                out.extend_from_slice(name.as_bytes());
            }
            PureType::Enum(name) => {
                out.extend_from_slice(b"enum:");
                out.extend_from_slice(name.as_bytes());
            }
            PureType::List(inner) => {
                out.extend_from_slice(b"list<");
                inner.encode_hash(out);
                out.push(b'>');
            }
            PureType::Option(inner) => {
                out.extend_from_slice(b"option<");
                inner.encode_hash(out);
                out.push(b'>');
            }
            PureType::Map(inner) => {
                out.extend_from_slice(b"map<");
                inner.encode_hash(out);
                out.push(b'>');
            }
            PureType::Result(ok, err) => {
                out.extend_from_slice(b"result<");
                ok.encode_hash(out);
                out.push(b',');
                err.encode_hash(out);
                out.push(b'>');
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PureExpr {
    pub ty: PureType,
    pub kind: PureKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PureKind {
    Const(PureValue),
    Var(String),
    Field(Box<PureExpr>, String),
    Call {
        target: PureCallTarget,
        args: Vec<PureExpr>,
    },
    Unary {
        op: UnaryOp,
        value: Box<PureExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<PureExpr>,
        right: Box<PureExpr>,
    },
    If {
        condition: Box<PureExpr>,
        then_branch: Box<PureExpr>,
        else_branch: Box<PureExpr>,
    },
    Block {
        bindings: Vec<(String, PureExpr)>,
        result: Box<PureExpr>,
    },
    List(Vec<PureExpr>),
    Record {
        fields: Vec<(String, PureExpr)>,
    },
    Match {
        scrutinee: Box<PureExpr>,
        arms: Vec<PureMatchArm>,
    },
    Enum {
        enum_name: String,
        variant: String,
        fields: Vec<(String, PureExpr)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PurePattern {
    Wildcard,
    Literal(PureValue),
    Variant {
        enum_name: String,
        variant: String,
        fields: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PureMatchArm {
    pub pattern: PurePattern,
    pub body: PureExpr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckedFunction {
    pub package: String,
    pub name: String,
    pub source_digest: u64,
    pub span: Span,
    pub params: Vec<(String, PureType)>,
    pub return_type: PureType,
    pub body: Arc<PureExpr>,
}
