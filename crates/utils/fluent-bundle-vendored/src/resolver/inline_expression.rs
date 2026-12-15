use super::scope::{BoundedWriter, Scope, argument_payload_bytes};
use super::{ResolveValue, ResolverError, WriteValue};

use std::borrow::Borrow;
use std::fmt;

use fluent_syntax::ast;
use fluent_syntax::unicode::unescape_unicode;

use crate::entry::GetEntry;
use crate::memoizer::MemoizerKind;
use crate::resource::FluentResource;
use crate::types::{FluentNumber, FluentValue};

impl<'bundle> WriteValue<'bundle> for ast::InlineExpression<&'bundle str> {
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
        match self {
            Self::StringLiteral { value } => unescape_unicode(w, value),
            Self::MessageReference { id, attribute } => {
                if let Some(msg) = scope.bundle.get_entry_message(id.name) {
                    if let Some(attr) = attribute {
                        msg.attributes
                            .iter()
                            .find_map(|a| {
                                if !scope.consume_step() {
                                    Some(Ok(()))
                                } else if a.id.name == attr.name {
                                    Some(scope.track(w, &a.value, self))
                                } else {
                                    None
                                }
                            })
                            .unwrap_or_else(|| scope.write_ref_error(w, self))
                    } else {
                        msg.value
                            .as_ref()
                            .map(|value| scope.track(w, value, self))
                            .unwrap_or_else(|| {
                                scope.add_error(ResolverError::NoValue(id.name.to_string()));
                                w.write_char('{')?;
                                self.write_error(w)?;
                                w.write_char('}')
                            })
                    }
                } else {
                    scope.write_ref_error(w, self)
                }
            }
            Self::NumberLiteral { value } => {
                // The enclosing expression has already acquired a frame.
                // Do not count its numeric leaf again as an argument frame.
                let number = match FluentNumber::try_exact_literal(value) {
                    Ok(number) => FluentValue::Number(number),
                    Err(_) => {
                        scope.add_error(ResolverError::InvalidNumber);
                        scope.dirty = true;
                        FluentValue::Error
                    }
                };
                scope.write_value(w, &number)
            }
            Self::TermReference {
                id,
                attribute,
                arguments,
            } => {
                if !scope.consume_step() {
                    return Ok(());
                }
                // Resolve the precise term target before evaluating any
                // arguments, including attribute references used as selectors.
                let Some(term) = scope.bundle.get_entry_term(id.name) else {
                    return scope.write_ref_error(w, self);
                };
                let pattern = if let Some(attr) = attribute {
                    let mut found = None;
                    for candidate in &term.attributes {
                        if !scope.consume_step() {
                            return Ok(());
                        }
                        if candidate.id.name == attr.name {
                            found = Some(&candidate.value);
                            break;
                        }
                    }
                    let Some(pattern) = found else {
                        return scope.write_ref_error(w, self);
                    };
                    pattern
                } else {
                    &term.value
                };
                let before = scope.error_count;
                let (resolved_positional, resolved_named_args) =
                    scope.get_arguments(arguments.as_ref());
                if scope.dirty || scope.error_count != before {
                    return Ok(());
                }
                if resolved_positional
                    .iter()
                    .any(|value| matches!(value, FluentValue::Error))
                    || resolved_named_args
                        .iter()
                        .any(|(_, value)| matches!(value, FluentValue::Error))
                {
                    return scope.write_ref_error(w, self);
                }

                // Each term has its own arguments; restore the caller's scope
                // even when the nested reference produces a resolver/write error.
                let previous_args = scope.local_args.replace(resolved_named_args);
                let result = scope.track(w, pattern, self);
                scope.local_args = previous_args;
                result
            }
            Self::FunctionReference { id, arguments } => {
                match scope.resolve_function(id.name, arguments) {
                    Some(FluentValue::Error) if scope.limit_hit() => {
                        Ok(())
                    }
                    Some(FluentValue::Error) => self.write_error(w),
                    Some(value) => scope.write_value(w, &value),
                    None => {
                        w.write_char('{')?;
                        self.write_error(w)?;
                        w.write_char('}')
                    }
                }
            }
            Self::VariableReference { id } => {
                let args = scope.local_args.as_ref().or(scope.args);

                if let Some(arg) = args.and_then(|args| args.get(id.name)) {
                    if matches!(arg, FluentValue::Error | FluentValue::None) {
                        return scope.write_ref_error(w, self);
                    }
                    // Keep the argument borrowed; do not clone its payload just
                    // to obtain a mutable scope for reporting a limit failure.
                    if let Some(formatter) = scope.bundle.formatter
                        && let Some(value) = formatter(arg, &scope.bundle.intls)
                    {
                        return w.write_str(&value);
                    }
                    if matches!(arg, FluentValue::Number(number) if number.exceeds_string_output_limit()) {
                        scope.fail_output_limit();
                        return Ok(());
                    }
                    arg.write_without_formatter(w, scope)
                } else {
                    // Interpolation requires a value even inside a term.
                    // Only selector resolution may omit a term parameter to
                    // intentionally choose a default variant.
                    scope.add_error(self.into());
                    w.write_char('{')?;
                    self.write_error(w)?;
                    w.write_char('}')
                }
            }
            Self::Placeable { expression } => {
                if scope.consume_placeable() {
                    expression.write(w, scope)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn write_error<W>(&self, w: &mut W) -> fmt::Result
    where
        W: fmt::Write,
    {
        match self {
            Self::MessageReference {
                id,
                attribute: Some(attribute),
            } => write!(w, "{}.{}", id.name, attribute.name),
            Self::MessageReference {
                id,
                attribute: None,
            } => w.write_str(id.name),
            Self::TermReference {
                id,
                attribute: Some(attribute),
                ..
            } => write!(w, "-{}.{}", id.name, attribute.name),
            Self::TermReference {
                id,
                attribute: None,
                ..
            } => write!(w, "-{}", id.name),
            Self::FunctionReference { id, .. } => write!(w, "{}()", id.name),
            Self::VariableReference { id } => write!(w, "${}", id.name),
            // A nested expression or literal selector can be on the error
            // path when a descendant exhausts the placeable budget. Do not
            // recurse into the failed expression or expose literal values.
            Self::Placeable { .. } | Self::StringLiteral { .. } | Self::NumberLiteral { .. } => {
                w.write_str("...")
            }
        }
    }
}

impl<'bundle> ResolveValue<'bundle> for ast::InlineExpression<&'bundle str> {
    fn resolve<'ast, 'args, 'errors, R, M>(
        &'ast self,
        scope: &mut Scope<'bundle, 'ast, 'args, 'errors, R, M>,
    ) -> FluentValue<'bundle>
    where
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        scope.with_expression(FluentValue::Error, |scope| match self {
            Self::StringLiteral { value } => {
                // Decode into a bounded buffer instead of allocating from the
                // authored length (which may include escapes).
                let mut result = String::new();
                let mut writer = BoundedWriter::with_limit(&mut result, scope.remaining_argument_bytes);
                let status = unescape_unicode(&mut writer, value);
                if writer.exceeded {
                    scope.fail_output_limit();
                    return FluentValue::Error;
                }
                status.expect("Failed to write to a string.");
                if scope.charge_argument_bytes(result.len()) {
                    result.into()
                } else {
                    FluentValue::Error
                }
            }
            Self::NumberLiteral { value } => match FluentNumber::try_exact_literal(value) {
                Ok(number) => FluentValue::Number(number),
                Err(_) => {
                    scope.add_error(ResolverError::InvalidNumber);
                    scope.dirty = true;
                    FluentValue::Error
                }
            },
            Self::VariableReference { id } => {
                if let Some(local_args) = &scope.local_args {
                    if let Some(arg) = local_args.get(id.name) {
                        // An explicit missing/error value is not an omitted term parameter.
                        if matches!(arg, FluentValue::Error | FluentValue::None) {
                            scope.add_error(self.into());
                            return FluentValue::Error;
                        }
                        let bytes = argument_payload_bytes(arg);
                        if bytes > scope.remaining_argument_bytes {
                            scope.fail_output_limit();
                            return FluentValue::Error;
                        }
                        scope.remaining_argument_bytes -= bytes;
                        return arg.clone();
                    }
                } else if let Some(arg) = scope.args.and_then(|args| args.get(id.name)) {
                    if matches!(arg, FluentValue::Error | FluentValue::None) {
                        scope.add_error(self.into());
                        return FluentValue::Error;
                    }
                    let bytes = argument_payload_bytes(arg);
                    if bytes > scope.remaining_argument_bytes {
                        scope.fail_output_limit();
                        return FluentValue::Error;
                    }
                    scope.remaining_argument_bytes -= bytes;
                    return arg.into_owned();
                }

                if scope.local_args.is_none() {
                    scope.add_error(self.into());
                }
                FluentValue::Error
            }
            Self::FunctionReference { id, arguments } => scope
                .resolve_function(id.name, arguments)
                .unwrap_or(FluentValue::Error),
            _ => {
                let before = scope.error_count;
                let mut result = String::new();
                let mut writer = BoundedWriter::with_limit(&mut result, scope.remaining_argument_bytes);
                let status = self.write(&mut writer, scope);
                if writer.exceeded {
                    scope.fail_output_limit();
                    return FluentValue::Error;
                }
                status.expect("Failed to write to a string.");
                if scope.dirty
                    || scope.error_count != before
                    || !scope.charge_argument_bytes(result.len())
                {
                    FluentValue::Error
                } else {
                    result.into()
                }
            }
        })
    }
}
