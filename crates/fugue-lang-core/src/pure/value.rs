//! Strict typed conversion between Rust values and pure Fugue values.

use std::collections::BTreeMap;
use std::fmt;

use crate::ir::pure::{PureType, PureValue};
use crate::ir::{AssetRef, Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionError {
    pub path: String,
    pub message: String,
}

impl ConversionError {
    pub fn root(message: impl Into<String>) -> Self {
        Self {
            path: String::new(),
            message: message.into(),
        }
    }

    pub fn field(field: impl AsRef<str>, message: impl Into<String>) -> Self {
        Self {
            path: field.as_ref().to_owned(),
            message: message.into(),
        }
    }

    pub fn with_field(mut self, field: &str) -> Self {
        self.path = if self.path.is_empty() {
            field.to_owned()
        } else if self.path.starts_with('[') {
            format!("{field}{}", self.path)
        } else {
            format!("{field}.{}", self.path)
        };
        self
    }

    pub fn with_index(mut self, index: usize) -> Self {
        self.path = if self.path.is_empty() {
            format!("[{index}]")
        } else {
            format!("[{index}].{}", self.path)
        };
        self
    }

    pub fn describe(&self) -> String {
        if self.path.is_empty() {
            self.message.clone()
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.describe())
    }
}

impl std::error::Error for ConversionError {}

/// Strict conversion between a Rust type and a pure Fugue value.
pub trait FugueValue: Sized {
    fn pure_type() -> PureType;
    fn to_pure(&self) -> PureValue;
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError>;
}

fn mismatch(expected: &PureType, value: &PureValue) -> ConversionError {
    ConversionError::root(format!(
        "expected {} but got {}",
        expected.name(),
        value.value_type().name()
    ))
}

impl FugueValue for () {
    fn pure_type() -> PureType {
        PureType::Unit
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Unit
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::Unit => Ok(()),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for bool {
    fn pure_type() -> PureType {
        PureType::Bool
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Bool(*self)
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::Bool(value) => Ok(*value),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for i64 {
    fn pure_type() -> PureType {
        PureType::I64
    }
    fn to_pure(&self) -> PureValue {
        PureValue::I64(*self)
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::I64(value) => Ok(*value),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for f64 {
    fn pure_type() -> PureType {
        PureType::F64
    }
    fn to_pure(&self) -> PureValue {
        PureValue::F64(*self)
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::F64(value) => Ok(*value),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for String {
    fn pure_type() -> PureType {
        PureType::String
    }
    fn to_pure(&self) -> PureValue {
        PureValue::String(self.clone())
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::String(value) => Ok(value.clone()),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for Duration {
    fn pure_type() -> PureType {
        PureType::Duration
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Duration(*self)
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::Duration(value) => Ok(*value),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for AssetRef {
    fn pure_type() -> PureType {
        PureType::Asset(String::new())
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Asset(self.clone())
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::Asset(value) if !value.locator.trim().is_empty() => Ok(value.clone()),
            PureValue::Asset(_) => Err(ConversionError::root("asset locator is empty")),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for u16 {
    fn pure_type() -> PureType {
        PureType::F64
    }
    fn to_pure(&self) -> PureValue {
        PureValue::F64(f64::from(*self))
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::F64(number)
                if number.is_finite()
                    && number.fract() == 0.0
                    && *number >= 0.0
                    && *number <= f64::from(u16::MAX) =>
            {
                Ok(*number as u16)
            }
            PureValue::F64(_) => Err(ConversionError::root("expected a u16-range integer")),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl FugueValue for u32 {
    fn pure_type() -> PureType {
        PureType::I64
    }
    fn to_pure(&self) -> PureValue {
        PureValue::I64(i64::from(*self))
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::I64(number) if *number >= 0 && *number <= i64::from(u32::MAX) => {
                Ok(*number as u32)
            }
            PureValue::I64(_) => Err(ConversionError::root("expected a u32-range integer")),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl<T: FugueValue> FugueValue for Vec<T> {
    fn pure_type() -> PureType {
        PureType::List(Box::new(T::pure_type()))
    }
    fn to_pure(&self) -> PureValue {
        PureValue::List(self.iter().map(FugueValue::to_pure).collect())
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        let PureValue::List(values) = value else {
            return Err(mismatch(&Self::pure_type(), value));
        };
        values
            .iter()
            .enumerate()
            .map(|(index, value)| T::from_pure(value).map_err(|error| error.with_index(index)))
            .collect()
    }
}

impl<T: FugueValue> FugueValue for Option<T> {
    fn pure_type() -> PureType {
        PureType::Option(Box::new(T::pure_type()))
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Option(self.as_ref().map(|value| Box::new(value.to_pure())))
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::Option(Some(value)) => T::from_pure(value).map(Some),
            PureValue::Option(None) => Ok(None),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

impl<T: FugueValue> FugueValue for BTreeMap<String, T> {
    fn pure_type() -> PureType {
        PureType::Map(Box::new(T::pure_type()))
    }
    fn to_pure(&self) -> PureValue {
        PureValue::Map(
            self.iter()
                .map(|(key, value)| (key.clone(), value.to_pure()))
                .collect(),
        )
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        let PureValue::Map(values) = value else {
            return Err(mismatch(&Self::pure_type(), value));
        };
        values
            .iter()
            .map(|(key, value)| {
                T::from_pure(value)
                    .map(|value| (key.clone(), value))
                    .map_err(|error| error.with_field(key))
            })
            .collect()
    }
}

impl<T: FugueValue, E: FugueValue> FugueValue for Result<T, E> {
    fn pure_type() -> PureType {
        PureType::Result(Box::new(T::pure_type()), Box::new(E::pure_type()))
    }
    fn to_pure(&self) -> PureValue {
        match self {
            Ok(value) => PureValue::ResultOk(Box::new(value.to_pure())),
            Err(value) => PureValue::ResultErr(Box::new(value.to_pure())),
        }
    }
    fn from_pure(value: &PureValue) -> Result<Self, ConversionError> {
        match value {
            PureValue::ResultOk(value) => T::from_pure(value).map(Ok),
            PureValue::ResultErr(value) => E::from_pure(value).map(Err),
            other => Err(mismatch(&Self::pure_type(), other)),
        }
    }
}

/// Compare declared and host types, allowing short record names and wildcard
/// asset kinds where Rust only knows `AssetRef`.
pub fn pure_types_compatible(left: &PureType, right: &PureType) -> bool {
    use PureType::*;
    match (left, right) {
        (Asset(a), Asset(b)) => a.is_empty() || b.is_empty() || a == b,
        (Record(a), Record(b)) => a == b || a.rsplit("::").next() == b.rsplit("::").next(),
        (List(a), List(b)) => pure_types_compatible(a, b),
        (Option(a), Option(b)) => pure_types_compatible(a, b),
        (Map(a), Map(b)) => pure_types_compatible(a, b),
        (Result(a_ok, a_err), Result(b_ok, b_err)) => {
            pure_types_compatible(a_ok, b_ok) && pure_types_compatible(a_err, b_err)
        }
        (a, b) => a == b,
    }
}

/// Positional argument tuple accepted by a typed package export.
pub trait FugueArgs: Sized {
    fn pure_types() -> Vec<PureType>;
    fn into_pure(self) -> Vec<PureValue>;
}

impl FugueArgs for () {
    fn pure_types() -> Vec<PureType> {
        Vec::new()
    }
    fn into_pure(self) -> Vec<PureValue> {
        Vec::new()
    }
}

macro_rules! impl_fugue_args {
    ($($ty:ident),+) => {
        impl<$($ty: FugueValue),+> FugueArgs for ($($ty,)+) {
            fn pure_types() -> Vec<PureType> {
                vec![$($ty::pure_type()),+]
            }
            #[allow(non_snake_case)]
            fn into_pure(self) -> Vec<PureValue> {
                let ($($ty,)+) = self;
                vec![$($ty.to_pure()),+]
            }
        }
    };
}
impl_fugue_args!(A);
impl_fugue_args!(A, B);
impl_fugue_args!(A, B, C);
impl_fugue_args!(A, B, C, D);
impl_fugue_args!(A, B, C, D, E);
impl_fugue_args!(A, B, C, D, E, F);
