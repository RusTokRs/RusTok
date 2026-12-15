/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Checked conversion before Fluent's f64-backed argument representation.

use std::borrow::Cow;
use std::fmt;

use fluent_bundle::FluentValue;
use fluent_bundle::types::FluentNumber;

use crate::decimal::{is_safe_fluent_number, valid_number_literal};

/// Failure to construct a checked Fluent argument. No input value is retained.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FluentArgumentError {
    /// The number cannot be represented faithfully by Fluent's bounded numeric contract.
    InvalidNumber,
    /// An explicit Fluent error sentinel is not a valid argument.
    InvalidValue,
}

impl fmt::Display for FluentArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidNumber => "Number is outside the lossless Fluent argument contract",
            Self::InvalidValue => "Invalid Fluent argument",
        })
    }
}

impl std::error::Error for FluentArgumentError {}

/// Converts an argument before it is inserted into Fluent's f64-backed storage.
///
/// Integer primitives (including references) are checked against their original
/// decimal value. Float inputs are already approximate and only their current
/// representation is checked. Preconstructed Fluent values cannot recover any
/// precision lost before this conversion. Exact business decimals should use
/// the dedicated display formatters and string arguments.
pub trait TryFluentValue<'a> {
    /// Returns the checked value or a typed argument error.
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError>;
}

fn checked_value(value: FluentValue<'_>) -> Result<FluentValue<'_>, FluentArgumentError> {
    match &value {
        FluentValue::Number(number) if !is_safe_fluent_number(number) => {
            Err(FluentArgumentError::InvalidNumber)
        }
        FluentValue::Error => Err(FluentArgumentError::InvalidValue),
        _ => Ok(value),
    }
}

macro_rules! integer_arguments {
    ($($ty:ty),+ $(,)?) => {$(
        impl<'a> TryFluentValue<'a> for $ty {
            fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
                let raw = self.to_string();
                if !valid_number_literal(&raw) {
                    return Err(FluentArgumentError::InvalidNumber);
                }
                checked_value(FluentValue::from(self))
            }
        }

        impl<'a> TryFluentValue<'a> for &$ty {
            fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
                (*self).try_into_fluent_value()
            }
        }
    )+};
}

integer_arguments!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

macro_rules! float_arguments {
    ($($ty:ty),+ $(,)?) => {$(
        impl<'a> TryFluentValue<'a> for $ty {
            fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
                checked_value(FluentValue::from(self))
            }
        }

        impl<'a> TryFluentValue<'a> for &$ty {
            fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
                (*self).try_into_fluent_value()
            }
        }
    )+};
}

float_arguments!(f32, f64);

impl<'a> TryFluentValue<'a> for FluentValue<'a> {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        checked_value(self)
    }
}

impl<'a> TryFluentValue<'a> for FluentNumber {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        checked_value(FluentValue::Number(self))
    }
}

impl<'a> TryFluentValue<'a> for &FluentValue<'a> {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        checked_value(self.clone())
    }
}

impl<'a> TryFluentValue<'a> for &FluentNumber {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        checked_value(FluentValue::Number(self.clone()))
    }
}

impl<'a> TryFluentValue<'a> for String {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        Ok(self.into())
    }
}

impl<'a> TryFluentValue<'a> for &'a str {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        Ok(self.into())
    }
}

impl<'a> TryFluentValue<'a> for &'a String {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        self.as_str().try_into_fluent_value()
    }
}

impl<'a> TryFluentValue<'a> for Cow<'a, str> {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        Ok(self.into())
    }
}

// None remains representable for optional caller arguments. A resolver read of
// that missing value fails; unused optional arguments remain harmless.
impl<'a, T: TryFluentValue<'a>> TryFluentValue<'a> for Option<T> {
    fn try_into_fluent_value(self) -> Result<FluentValue<'a>, FluentArgumentError> {
        match self {
            Some(value) => value.try_into_fluent_value(),
            None => Ok(FluentValue::None),
        }
    }
}
