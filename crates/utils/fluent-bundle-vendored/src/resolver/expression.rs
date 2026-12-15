use super::WriteValue;
use super::scope::Scope;

use std::borrow::Borrow;
use std::fmt;

use fluent_syntax::ast;
use icu_plurals::PluralOperands;

use crate::memoizer::MemoizerKind;
use crate::resolver::{ResolveValue, ResolverError};
use crate::resource::FluentResource;
use crate::types::{FluentNumber, FluentValue};

impl<'bundle> WriteValue<'bundle> for ast::Expression<&'bundle str> {
    fn write<'ast, 'args, 'errors, W, R, M>(
        &'ast self,
        w: &mut W,
        scope: &mut Scope<'bundle, 'ast, 'args, 'errors, R, M>,
    ) -> fmt::Result
    where
        W: fmt::Write,
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        scope.with_expression(Ok(()), |scope| match self {
            Self::Inline(exp) => exp.write(w, scope),
            Self::Select { selector, variants } => {
                let before = scope.error_count;
                let selector = selector.resolve(scope);
                // An omitted term-local selector is allowed to choose its
                // default; a reported resolver failure must not execute it.
                if scope.dirty || scope.error_count != before {
                    return Ok(());
                }
                // Numeric-only/default-only selects also need admission:
                // an exact match must not bypass the numeric operand guard.
                if let FluentValue::Number(ref number) = selector
                    && PluralOperands::try_from(number).is_err()
                {
                    scope.add_error(ResolverError::InvalidNumber);
                    scope.dirty = true;
                    return Ok(());
                }
                match selector {
                    FluentValue::String(_) | FluentValue::Number(_) => {
                        for variant in variants {
                            if !scope.consume_step() {
                                return Ok(());
                            }
                            let key = match variant.key {
                                ast::VariantKey::Identifier { name } => name.into(),
                                ast::VariantKey::NumberLiteral { value } => {
                                    match FluentNumber::try_exact_literal(value) {
                                        Ok(number) => FluentValue::Number(number),
                                        Err(_) => {
                                            scope.add_error(ResolverError::InvalidNumber);
                                            scope.dirty = true;
                                            return Ok(());
                                        }
                                    }
                                }
                            };
                            match key.try_matches(&selector, scope) {
                                Ok(true) => return variant.value.write(w, scope),
                                Ok(false) => {}
                                Err(error) => {
                                    scope.add_error(error);
                                    scope.dirty = true;
                                    return Ok(());
                                }
                            }
                        }
                    }
                    _ => {}
                }

                for variant in variants {
                    if !scope.consume_step() {
                        return Ok(());
                    }
                    if variant.default {
                        return variant.value.write(w, scope);
                    }
                }
                scope.add_error(ResolverError::MissingDefault);
                Ok(())
            }
        })
    }

    fn write_error<W>(&self, w: &mut W) -> fmt::Result
    where
        W: fmt::Write,
    {
        match self {
            Self::Inline(exp) => exp.write_error(w),
            Self::Select { selector, .. } => selector.write_error(w),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::resolver::ResolverError;
    use crate::types::{FluentNumber, FluentNumberOptions};
    use crate::{FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue};

    #[test]
    fn invalid_plural_operands_are_reported_instead_of_panicking_or_defaulting() {
        const SOURCE: &str = "items = { $count ->\n    [one] one\n   *[other] other\n}\n";
        let resource = FluentResource::try_new(SOURCE.to_string()).expect("valid resource");
        let mut bundle: FluentBundle<FluentResource> =
            FluentBundle::new(vec!["en".parse().unwrap()]);
        bundle
            .add_resource(resource)
            .expect("resource registration");
        let message = bundle.get_message("items").expect("message");
        let pattern = message.value().expect("message value");

        let invalid_numbers = [
            FluentNumber::new(1e-30, FluentNumberOptions::default()),
            FluentNumber::new(
                1.0,
                FluentNumberOptions {
                    minimum_fraction_digits: Some(usize::MAX),
                    ..Default::default()
                },
            ),
        ];
        for number in invalid_numbers {
            let mut args = FluentArgs::new();
            args.set("count", FluentValue::Number(number));
            let mut errors = Vec::new();
            let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
            assert!(
                errors.iter().any(|error| matches!(
                    error,
                    FluentError::ResolverError(ResolverError::InvalidNumber)
                )),
                "invalid plural operands must produce a typed resolver error"
            );
        }
    }
}
