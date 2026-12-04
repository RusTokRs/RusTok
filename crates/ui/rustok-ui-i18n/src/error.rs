/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::fmt;

/// Reason why a message key failed validation.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageKeyError {
    /// The message key was empty.
    Empty,
    /// The message key length exceeded the maximum supported byte length.
    TooLong { length: usize, max_len: usize },
    /// The message key contains Unicode control characters.
    InvalidCharacters,
    /// The message key is not a valid Fluent message identifier or dotted alias.
    InvalidSyntax,
}

impl fmt::Display for MessageKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "Message key cannot be empty"),
            Self::TooLong { length, max_len } => {
                write!(
                    f,
                    "Message key length {length} bytes exceeds the maximum supported of {max_len} bytes"
                )
            }
            Self::InvalidCharacters => {
                write!(f, "Message key contains Unicode control characters")
            }
            Self::InvalidSyntax => write!(
                f,
                "Message key must start with an ASCII letter and contain only ASCII letters, digits, '_', '-', or '.'"
            ),
        }
    }
}

/// Errors that can occur when building and parsing a Fluent bundle.
///
/// This enum is non-exhaustive so new diagnostics can be added without forcing
/// downstream consumers to update exhaustive matches. Match the variants you
/// need and keep a wildcard arm for forward compatibility.
#[non_exhaustive]
#[derive(Debug)]
pub enum BundleBuildError {
    /// The specified locale string exceeds the supported bounded input length.
    LocaleTooLong { length: usize, max_len: usize },
    /// The specified locale string failed to parse into a valid LanguageIdentifier.
    InvalidLocale {
        locale: String,
        source: unic_langid::LanguageIdentifierError,
    },
    /// The configured default locale failed to parse into a valid LanguageIdentifier.
    InvalidDefaultLocale {
        locale: String,
        source: unic_langid::LanguageIdentifierError,
    },
    /// The configured default locale has no exact catalog entry.
    MissingDefaultLocale { locale: String },
    /// One FTL resource exceeds the supported source byte length.
    ResourceTooLarge {
        locale: String,
        length: usize,
        max_bytes: usize,
    },
    /// Aggregate declared source bytes exceed the supported catalog envelope.
    CatalogTooLarge { length: usize, max_bytes: usize },
    /// Too many locale/source pairs were supplied, including duplicates.
    TooManyCatalogDeclarations { count: usize, max_count: usize },
    /// The FTL resource syntax is invalid.
    FluentParse { locale: String, errors: Vec<String> },
    /// Failed to add resource to bundle.
    AddResource {
        locale: String,
        errors: Vec<fluent_bundle::FluentError>,
    },
    /// More than one bundle normalized to the same locale key.
    DuplicateLocale { locale: String },
    /// Message in a non-default locale has a different variable set than the default locale.
    MessageSchemaMismatch {
        locale: String,
        message: String,
        expected: Vec<String>,
        actual: Vec<String>,
    },
    /// Message in a non-default locale does not exist in the default locale schema.
    ExtraMessage { locale: String, message: String },
    /// A localized message defines a value while the default message is attribute-only.
    ExtraMessageValue { locale: String, message: String },
    /// A localized message attribute is missing from the default locale schema.
    ExtraMessageAttribute {
        locale: String,
        message: String,
        attribute: String,
    },
    /// A localized message attribute has a different variable set than the default locale.
    MessageAttributeSchemaMismatch {
        locale: String,
        message: String,
        attribute: String,
        expected: Vec<String>,
        actual: Vec<String>,
    },
    /// A public message or attribute identifier cannot be addressed by runtime lookup.
    InvalidEntryIdentifier {
        locale: String,
        message: String,
        attribute: Option<String>,
        reason: MessageKeyError,
    },
    /// A Fluent message or term identifier is duplicated in one resource.
    DuplicateEntry { locale: String, entry: String },
    /// A message/term pattern references an entry that does not exist.
    UnresolvedReference {
        locale: String,
        message: String,
        reference: String,
    },
    /// A pattern calls a Fluent function not registered by this runtime.
    UnsupportedFunction {
        locale: String,
        message: String,
        function: String,
    },
    /// A term invocation supplies positional arguments that Fluent cannot bind.
    InvalidTermArguments { locale: String, message: String },
    /// Legacy diagnostic for the unpatched Fluent 0.16 term-scope bug.
    /// Retained for public API compatibility; the current resolver restores scope
    /// and resource admission no longer emits this variant.
    UnsafeTermScope { locale: String, term: String },
    /// A select expression contains multiple variants with the same key.
    DuplicateVariantKey { locale: String, message: String },
    /// A pattern contains an unsafe number literal or unsupported NUMBER options.
    InvalidNumber { locale: String, message: String },
    /// A pattern contains an invalid DATETIME literal or unsupported options.
    InvalidDateTime { locale: String, message: String },
    /// A resource exceeds the bounded work budget for expanded variable schemas.
    /// The diagnostic does not retain the variable name or source payload.
    SchemaExpansionLimit { locale: String, max_units: usize },
    /// A message/term reference graph contains a cycle.
    CyclicReference { locale: String, reference: String },
}

impl fmt::Display for BundleBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LocaleTooLong { length, max_len } => {
                write!(
                    f,
                    "Locale length {length} bytes exceeds the supported maximum of {max_len} bytes"
                )
            }
            Self::InvalidLocale { locale, source } => {
                write!(f, "Invalid locale '{locale}': {source}")
            }
            Self::InvalidDefaultLocale { locale, source } => {
                write!(f, "Invalid default locale '{locale}': {source}")
            }
            Self::MissingDefaultLocale { locale } => {
                write!(
                    f,
                    "Default locale '{locale}' is not present in the Fluent catalog"
                )
            }
            Self::ResourceTooLarge {
                locale,
                length,
                max_bytes,
            } => write!(
                f,
                "FTL resource for locale '{locale}' has {length} bytes, exceeding {max_bytes}"
            ),
            Self::CatalogTooLarge { length, max_bytes } => write!(
                f,
                "FTL catalog has {length} declared source bytes, exceeding {max_bytes}"
            ),
            Self::TooManyCatalogDeclarations { count, max_count } => write!(
                f,
                "FTL catalog has {count} declarations, exceeding {max_count}"
            ),
            Self::FluentParse { locale, errors } => {
                write!(f, "Fluent parse errors for locale '{locale}': {errors:?}")
            }
            Self::AddResource { locale, errors } => {
                write!(
                    f,
                    "Failed to add resource for locale '{locale}': {errors:?}"
                )
            }
            Self::DuplicateLocale { locale } => {
                write!(f, "Duplicate Fluent catalog locale '{locale}'")
            }
            Self::MessageSchemaMismatch {
                locale,
                message,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "Message schema mismatch for '{message}' in locale '{locale}': expected variables {expected:?}, got {actual:?}"
                )
            }
            Self::ExtraMessage { locale, message } => {
                write!(
                    f,
                    "Message '{message}' in locale '{locale}' does not exist in default locale catalog"
                )
            }
            Self::ExtraMessageValue { locale, message } => {
                write!(
                    f,
                    "Message '{message}' in locale '{locale}' defines a value while the default locale message is attribute-only"
                )
            }
            Self::ExtraMessageAttribute {
                locale,
                message,
                attribute,
            } => {
                write!(
                    f,
                    "Attribute '{message}.{attribute}' in locale '{locale}' does not exist in the default locale catalog"
                )
            }
            Self::MessageAttributeSchemaMismatch {
                locale,
                message,
                attribute,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "Message attribute schema mismatch for '{message}.{attribute}' in locale '{locale}': expected variables {expected:?}, got {actual:?}"
                )
            }
            Self::InvalidEntryIdentifier {
                locale,
                message,
                attribute,
                reason,
            } => match attribute {
                Some(attribute) => write!(
                    f,
                    "Invalid Fluent attribute '{message}.{attribute}' in locale '{locale}': {reason}"
                ),
                None => write!(
                    f,
                    "Invalid Fluent message '{message}' in locale '{locale}': {reason}"
                ),
            },
            Self::DuplicateEntry { locale, entry } => {
                write!(f, "Duplicate Fluent entry '{entry}' in locale '{locale}'")
            }
            Self::UnresolvedReference {
                locale,
                message,
                reference,
            } => {
                write!(
                    f,
                    "Fluent pattern '{message}' in locale '{locale}' references missing entry '{reference}'"
                )
            }
            Self::UnsupportedFunction {
                locale,
                message,
                function,
            } => write!(
                f,
                "Fluent pattern '{message}' in locale '{locale}' calls unsupported function '{function}'"
            ),
            Self::InvalidTermArguments { locale, message } => write!(
                f,
                "Fluent pattern '{message}' in locale '{locale}' supplies unsupported positional term arguments"
            ),
            Self::UnsafeTermScope { locale, term } => write!(
                f,
                "Fluent term '{term}' in locale '{locale}' can read variables after a nested term clears its local arguments"
            ),
            Self::DuplicateVariantKey { locale, message } => write!(
                f,
                "Fluent pattern '{message}' in locale '{locale}' contains a duplicate select variant key"
            ),
            Self::InvalidNumber { locale, message } => write!(
                f,
                "Fluent pattern '{message}' in locale '{locale}' contains an unsafe number or unsupported NUMBER options"
            ),
            Self::InvalidDateTime { locale, message } => write!(
                f,
                "Fluent pattern '{message}' in locale '{locale}' contains an invalid DATETIME call"
            ),
            Self::SchemaExpansionLimit { locale, max_units } => write!(
                f,
                "Fluent schema expansion for locale '{locale}' exceeds the {max_units}-unit budget"
            ),
            Self::CyclicReference { locale, reference } => {
                write!(
                    f,
                    "Fluent reference cycle detected at '{reference}' in locale '{locale}'"
                )
            }
        }
    }
}

impl std::error::Error for BundleBuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidLocale { source, .. } | Self::InvalidDefaultLocale { source, .. } => {
                Some(source)
            }
            _ => None,
        }
    }
}

/// High-level i18n operations error.
///
/// This enum is non-exhaustive so the facade can grow new typed failures without
/// turning every downstream exhaustive match into a semver blocker.
#[non_exhaustive]
#[derive(Debug)]
pub enum I18nError {
    /// Bundle construction failed.
    BundleBuild(BundleBuildError),
    /// Message key was not found.
    MessageNotFound { locale: String, key: String },
    /// A message attribute was not found in any locale candidate.
    AttributeNotFound {
        locale: String,
        key: String,
        attribute: String,
    },
    /// Message formatting encountered errors.
    FormattingFailed {
        locale: String,
        key: String,
        errors: Vec<fluent_bundle::FluentError>,
    },
    /// A caller supplied Fluent's internal error sentinel as an argument.
    InvalidArgument { locale: String, key: String },
    /// A numeric argument exceeds Fluent's supported decimal/plural operand contract.
    InvalidNumericArgument { locale: String, key: String },
    /// A registered NUMBER function or numeric formatter could not produce a value.
    NumericFormattingFailed { locale: String, key: String },
    /// A registered DATETIME function could not format the supplied date/time.
    DateTimeFormattingFailed { locale: String, key: String },
    /// Message key is invalid.
    InvalidMessageKey {
        key: String,
        reason: MessageKeyError,
    },
    /// Message attribute identifier is invalid.
    InvalidMessageAttribute {
        attribute: String,
        reason: MessageKeyError,
    },
}

impl fmt::Display for I18nError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BundleBuild(err) => write!(f, "Bundle build error: {err}"),
            Self::MessageNotFound { locale, key } => {
                write!(f, "Message '{key}' not found for locale '{locale}'")
            }
            Self::AttributeNotFound {
                locale,
                key,
                attribute,
            } => {
                write!(
                    f,
                    "Attribute '{key}.{attribute}' not found for locale '{locale}'"
                )
            }
            Self::FormattingFailed {
                locale,
                key,
                errors,
            } => {
                write!(
                    f,
                    "Formatting errors for message '{key}' in locale '{locale}': {errors:?}"
                )
            }
            Self::InvalidArgument { locale, key } => write!(
                f,
                "Invalid argument for message '{key}' in locale '{locale}'"
            ),
            Self::InvalidNumericArgument { locale, key } => write!(
                f,
                "Invalid numeric argument for message '{key}' in locale '{locale}'"
            ),
            Self::NumericFormattingFailed { locale, key } => write!(
                f,
                "Numeric formatting failed for message '{key}' in locale '{locale}'"
            ),
            Self::DateTimeFormattingFailed { locale, key } => write!(
                f,
                "Date/time formatting failed for message '{key}' in locale '{locale}'"
            ),
            Self::InvalidMessageKey { key, reason } => {
                if key.is_empty() {
                    write!(f, "Invalid message key: {reason}")
                } else {
                    write!(f, "Invalid message key '{key}': {reason}")
                }
            }
            Self::InvalidMessageAttribute { attribute, reason } => {
                if attribute.is_empty() {
                    write!(f, "Invalid message attribute: {reason}")
                } else {
                    write!(f, "Invalid message attribute '{attribute}': {reason}")
                }
            }
        }
    }
}

impl std::error::Error for I18nError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BundleBuild(err) => Some(err),
            _ => None,
        }
    }
}

impl From<BundleBuildError> for I18nError {
    fn from(err: BundleBuildError) -> Self {
        Self::BundleBuild(err)
    }
}
