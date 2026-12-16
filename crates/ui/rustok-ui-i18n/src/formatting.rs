/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::cell::Cell;
use std::collections::BTreeSet;

use fluent_syntax::ast;

use crate::datetime::valid_datetime_call;
use crate::decimal::{valid_number_call, valid_number_literal};
use crate::dimension::is_display_number_selector;
use crate::error::BundleBuildError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormattingFailure {
    Number,
    DateTime,
}

impl FormattingFailure {
    pub(crate) fn bundle_error(self, locale: &str, message: String) -> BundleBuildError {
        match self {
            Self::Number => BundleBuildError::InvalidNumber {
                locale: locale.to_string(),
                message,
            },
            Self::DateTime => BundleBuildError::InvalidDateTime {
                locale: locale.to_string(),
                message,
            },
        }
    }
}

// Keep the first specific formatting failure in the current synchronous scope.
// The patched Fluent resolver reports generic callback errors; this marker
// preserves the public NUMBER/DATETIME classification and also covers failures
// from the value formatter. Restore nested scopes without retaining input values.
thread_local! {
    static FORMAT_FAILURE: Cell<Option<Option<FormattingFailure>>> = const { Cell::new(None) };
}

pub(crate) fn mark_format_failure(error: FormattingFailure) {
    FORMAT_FAILURE.with(|failure| {
        if failure.get() == Some(None) {
            failure.set(Some(Some(error)));
        }
    });
}

pub(crate) fn with_format_failure<T>(format: impl FnOnce() -> T) -> (T, Option<FormattingFailure>) {
    struct Restore(Option<Option<FormattingFailure>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FORMAT_FAILURE.with(|failure| failure.set(self.0));
        }
    }
    let _restore = Restore(FORMAT_FAILURE.with(|failure| failure.replace(Some(None))));
    let result = format();
    let failed = FORMAT_FAILURE.with(|failure| failure.get().flatten());
    (result, failed)
}

/// Validate function identities, calls, numeric literals and term arguments in
/// both resource admission and schema extraction, including nested expressions.
pub(crate) fn validate_pattern_formatting(
    locale: &str,
    message: &str,
    pattern: &ast::Pattern<&str>,
) -> Result<(), BundleBuildError> {
    let error = |failure: FormattingFailure| failure.bundle_error(locale, message.to_string());
    enum Pending<'a, 's> {
        Pattern(&'a ast::Pattern<&'s str>),
        Expression(&'a ast::Expression<&'s str>),
        Inline(&'a ast::InlineExpression<&'s str>),
    }
    let mut pending = vec![Pending::Pattern(pattern)];
    while let Some(next) = pending.pop() {
        match next {
            Pending::Pattern(pattern) => {
                for element in &pattern.elements {
                    if let ast::PatternElement::Placeable { expression } = element {
                        pending.push(Pending::Expression(expression));
                    }
                }
            }
            Pending::Expression(ast::Expression::Inline(inline)) => {
                pending.push(Pending::Inline(inline))
            }
            Pending::Expression(ast::Expression::Select { selector, variants }) => {
                if is_display_number_selector(selector) {
                    return Err(error(FormattingFailure::Number));
                }
                // A typed date is a display value, not a string or numeric
                // selector. Do not silently route a date to the default branch.
                if matches!(selector, ast::InlineExpression::FunctionReference { id, .. }
                    if id.name == crate::bundle::DATETIME_FUNCTION)
                {
                    return Err(error(FormattingFailure::DateTime));
                }
                pending.push(Pending::Inline(selector));
                let mut identifiers = BTreeSet::new();
                let mut numbers = BTreeSet::new();
                for variant in variants {
                    let unique = match &variant.key {
                        ast::VariantKey::Identifier { name } => identifiers.insert(*name),
                        ast::VariantKey::NumberLiteral { value } => {
                            if !valid_number_literal(value) {
                                return Err(error(FormattingFailure::Number));
                            }
                            let number = value
                                .parse::<f64>()
                                .map_err(|_| error(FormattingFailure::Number))?;
                            // Exact variants match numeric value, not authored scale.
                            // IEEE equality also treats signed zero as equal.
                            let bits = if number == 0.0 { 0 } else { number.to_bits() };
                            numbers.insert(bits)
                        }
                    };
                    if !unique {
                        return Err(BundleBuildError::DuplicateVariantKey {
                            locale: locale.to_string(),
                            message: message.to_string(),
                        });
                    }
                    pending.push(Pending::Pattern(&variant.value));
                }
            }
            Pending::Inline(ast::InlineExpression::NumberLiteral { value }) => {
                if !valid_number_literal(value) {
                    return Err(error(FormattingFailure::Number));
                }
            }
            Pending::Inline(ast::InlineExpression::Placeable { expression }) => {
                pending.push(Pending::Expression(expression));
            }
            Pending::Inline(ast::InlineExpression::FunctionReference { id, arguments }) => {
                if !matches!(
                    id.name,
                    crate::bundle::NUMBER_FUNCTION
                        | crate::bundle::DATETIME_FUNCTION
                        | crate::bundle::CURRENCY_FUNCTION
                        | crate::bundle::PERCENT_FUNCTION
                        | crate::bundle::UNIT_FUNCTION
                        | crate::bundle::RELATIVE_TIME_FUNCTION
                        | crate::bundle::LIST_FUNCTION
                ) {
                    return Err(BundleBuildError::UnsupportedFunction {
                        locale: locale.to_string(),
                        message: message.to_string(),
                        function: id.name.to_string(),
                    });
                }
                let valid_numeric_call = match id.name {
                    crate::bundle::NUMBER_FUNCTION => valid_number_call(arguments, None),
                    crate::bundle::CURRENCY_FUNCTION => {
                        valid_number_call(arguments, Some("currency"))
                    }
                    crate::bundle::PERCENT_FUNCTION => {
                        valid_number_call(arguments, Some("percent"))
                    }
                    crate::bundle::UNIT_FUNCTION => valid_number_call(arguments, Some("unit")),
                    crate::bundle::LIST_FUNCTION => crate::list::valid_list_call(arguments),
                    crate::bundle::RELATIVE_TIME_FUNCTION => {
                        valid_number_call(arguments, Some("relative"))
                    }
                    _ => true,
                };
                if !valid_numeric_call {
                    return Err(error(FormattingFailure::Number));
                }
                if id.name == crate::bundle::DATETIME_FUNCTION && !valid_datetime_call(arguments) {
                    return Err(error(FormattingFailure::DateTime));
                }
                // A direct nested built-in has a known result kind. Reject
                // impossible compositions at admission instead of trying to
                // parse localized display text as a domain decimal or date.
                if let [inner @ ast::InlineExpression::FunctionReference { id: inner_id, .. }] =
                    arguments.positional.as_slice()
                {
                    let outer_is_date = id.name == crate::bundle::DATETIME_FUNCTION;
                    let outer_is_currency = id.name == crate::bundle::CURRENCY_FUNCTION
                        || (id.name == crate::bundle::NUMBER_FUNCTION
                            && arguments.named.iter().any(|arg| {
                                arg.name.name == "style"
                                    && matches!(&arg.value, ast::InlineExpression::StringLiteral { value }
                                        if fluent_syntax::unicode::unescape_unicode_to_string(value).as_ref() == "currency")
                            }));
                    let inner_is_date = inner_id.name == crate::bundle::DATETIME_FUNCTION;
                    let inner_is_number = inner_id.name == crate::bundle::NUMBER_FUNCTION
                        && !is_display_number_selector(inner);
                    if is_display_number_selector(inner)
                        || (inner_is_date && !outer_is_date)
                        || (inner_is_number && outer_is_currency)
                    {
                        return Err(error(if outer_is_date {
                            FormattingFailure::DateTime
                        } else {
                            FormattingFailure::Number
                        }));
                    }
                }
                pending.extend(arguments.positional.iter().map(Pending::Inline));
                pending.extend(
                    arguments
                        .named
                        .iter()
                        .map(|argument| Pending::Inline(&argument.value)),
                );
            }
            Pending::Inline(ast::InlineExpression::TermReference {
                arguments: Some(arguments),
                ..
            }) => {
                // Fluent 0.16 evaluates but discards positional term arguments.
                // Only named arguments bind the term's local parameter scope.
                if !arguments.positional.is_empty() {
                    return Err(BundleBuildError::InvalidTermArguments {
                        locale: locale.to_string(),
                        message: message.to_string(),
                    });
                }
                pending.extend(
                    arguments
                        .named
                        .iter()
                        .map(|argument| Pending::Inline(&argument.value)),
                );
            }
            Pending::Inline(_) => {}
        }
    }
    Ok(())
}
