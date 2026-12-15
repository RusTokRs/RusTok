use fluent_syntax::ast::InlineExpression;
use std::error::Error;

/// Maps an [`InlineExpression`] into the kind of reference, with owned strings
/// that identify the expression. This makes it so that the [`InlineExpression`] can
/// be used to generate an error string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceKind {
    Function {
        id: String,
    },
    Message {
        id: String,
        attribute: Option<String>,
    },
    Term {
        id: String,
        attribute: Option<String>,
    },
    Variable {
        id: String,
    },
}

impl<T> From<&InlineExpression<T>> for ReferenceKind
where
    T: ToString,
{
    fn from(exp: &InlineExpression<T>) -> Self {
        match exp {
            InlineExpression::FunctionReference { id, .. } => Self::Function {
                id: id.name.to_string(),
            },
            InlineExpression::MessageReference { id, attribute } => Self::Message {
                id: id.name.to_string(),
                attribute: attribute.as_ref().map(|i| i.name.to_string()),
            },
            InlineExpression::TermReference { id, attribute, .. } => Self::Term {
                id: id.name.to_string(),
                attribute: attribute.as_ref().map(|i| i.name.to_string()),
            },
            InlineExpression::VariableReference { id, .. } => Self::Variable {
                id: id.name.to_string(),
            },
            _ => unreachable!(),
        }
    }
}

/// Errors generated during the process of resolving a fluent message into a string.
/// This process takes place in the `write` method of the `WriteValue` trait.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolverError {
    Reference(ReferenceKind),
    NoValue(String),
    MissingDefault,
    /// A registered function failed or received an unresolved argument.
    FunctionFailed {
        id: String,
    },
    /// A numeric value could not be converted into plural-rule operands.
    InvalidNumber,
    /// Locale-specific plural-rule data could not be loaded.
    PluralRulesUnavailable,
    Cyclic,
    TooManyPlaceables,
    /// Too many active recursive reference and call-argument frames.
    ResolutionDepthExceeded { max_depth: usize },
    /// The per-resolution work budget was exhausted.
    ResolutionLimitExceeded {
        max_steps: usize,
    },
    /// The active expression frame budget was exhausted.
    ExpressionDepthLimitExceeded {
        max_depth: usize,
    },
    /// A formatted buffer, cumulative string argument or diagnostic payload budget was exceeded.
    OutputLimitExceeded {
        max_bytes: usize,
    },
}

impl ResolverError {
    // Count owned identifier strings, not the fixed-size error enum.
    pub(super) fn payload_bytes(&self) -> usize {
        match self {
            Self::Reference(
                ReferenceKind::Function { id } | ReferenceKind::Variable { id },
            )
            | Self::NoValue(id)
            | Self::FunctionFailed { id } => id.len(),
            Self::Reference(
                ReferenceKind::Message { id, attribute }
                | ReferenceKind::Term { id, attribute },
            ) => id.len().saturating_add(attribute.as_ref().map_or(0, String::len)),
            _ => 0,
        }
    }
}

impl std::fmt::Display for ResolverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reference(exp) => match exp {
                ReferenceKind::Function { id } => write!(f, "Unknown function: {}()", id),
                ReferenceKind::Message {
                    id,
                    attribute: None,
                } => write!(f, "Unknown message: {}", id),
                ReferenceKind::Message {
                    id,
                    attribute: Some(attribute),
                } => write!(f, "Unknown attribute: {}.{}", id, attribute),
                ReferenceKind::Term {
                    id,
                    attribute: None,
                } => write!(f, "Unknown term: -{}", id),
                ReferenceKind::Term {
                    id,
                    attribute: Some(attribute),
                } => write!(f, "Unknown attribute: -{}.{}", id, attribute),
                ReferenceKind::Variable { id } => write!(f, "Unknown variable: ${}", id),
            },
            Self::NoValue(id) => write!(f, "No value: {}", id),
            Self::MissingDefault => f.write_str("No default"),
            Self::FunctionFailed { id } => write!(f, "Function failed: {}()", id),
            Self::InvalidNumber => f.write_str("Invalid number for plural rule selection"),
            Self::PluralRulesUnavailable => {
                f.write_str("Plural rules are unavailable for this locale")
            }
            Self::Cyclic => f.write_str("Cyclical dependency detected"),
            Self::TooManyPlaceables => f.write_str("Too many placeables"),
            Self::ResolutionDepthExceeded { max_depth } => {
                write!(f, "Fluent resolution depth exceeds {max_depth}")
            }
            Self::ResolutionLimitExceeded { max_steps } => {
                write!(f, "Fluent resolution exceeds the {max_steps}-step budget")
            }
            Self::ExpressionDepthLimitExceeded { max_depth } => {
                write!(f, "Fluent expression depth exceeds {max_depth}")
            }
            Self::OutputLimitExceeded { max_bytes } => {
                write!(f, "Fluent output exceeds the {max_bytes}-byte limit")
            }
        }
    }
}

impl<T> From<&InlineExpression<T>> for ResolverError
where
    T: ToString,
{
    fn from(exp: &InlineExpression<T>) -> Self {
        Self::Reference(exp.into())
    }
}

impl Error for ResolverError {}
