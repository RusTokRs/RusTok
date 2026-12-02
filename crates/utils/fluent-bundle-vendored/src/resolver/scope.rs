use crate::bundle::FluentBundle;
use crate::entry::GetEntry;
use crate::memoizer::MemoizerKind;
use crate::resolver::{ResolveValue, ResolverError, WriteValue};
use crate::types::FluentValue;
use crate::{FluentArgs, FluentError, FluentResource};
use fluent_syntax::ast;
use std::borrow::Borrow;
use std::fmt;

const MAX_PLACEABLES: u8 = 100;

/// State for a single `ResolveValue::to_value` call.
pub struct Scope<'bundle, 'ast, 'args, 'errors, R, M> {
    /// The current `FluentBundle` instance.
    pub bundle: &'bundle FluentBundle<R, M>,
    /// The current arguments passed by the developer.
    pub(super) args: Option<&'args FluentArgs<'args>>,
    /// Local args
    pub(super) local_args: Option<FluentArgs<'bundle>>,
    /// The running count of resolved placeables. Used to detect the Billion
    /// Laughs and Quadratic Blowup attacks.
    pub(super) placeables: u8,
    /// Tracks patterns to prevent infinite recursion.
    traveled: smallvec::SmallVec<[&'ast ast::Pattern<&'bundle str>; 2]>,
    /// Track errors accumulated during resolving.
    pub errors: Option<&'errors mut Vec<FluentError>>,
    /// Count failures even when the caller does not collect diagnostics.
    pub(super) error_count: usize,
    /// Makes the resolver bail.
    pub dirty: bool,
}

impl<'bundle, 'ast, 'args, 'errors, R, M> Scope<'bundle, 'ast, 'args, 'errors, R, M> {
    pub fn new(
        bundle: &'bundle FluentBundle<R, M>,
        args: Option<&'args FluentArgs>,
        errors: Option<&'errors mut Vec<FluentError>>,
    ) -> Self {
        Scope {
            bundle,
            args,
            local_args: None,
            placeables: 0,
            traveled: Default::default(),
            errors,
            error_count: 0,
            dirty: false,
        }
    }

    pub fn add_error(&mut self, error: ResolverError) {
        self.error_count = self.error_count.saturating_add(1);
        if let Some(errors) = self.errors.as_mut() {
            errors.push(error.into());
        }
    }

    /// Charge both pattern and nested inline placeables to the same budget.
    /// After exhaustion, do not increment again or emit duplicate errors.
    pub(super) fn consume_placeable(&mut self) -> bool {
        if self.dirty {
            return false;
        }
        if self.placeables >= MAX_PLACEABLES {
            self.dirty = true;
            self.add_error(ResolverError::TooManyPlaceables);
            return false;
        }
        self.placeables += 1;
        true
    }

    /// This method allows us to lazily add Pattern on the stack, only if the
    /// `Pattern::resolve` has been called on an empty stack.
    ///
    /// This is the case when pattern is called from Bundle and it allows us to fast-path
    /// simple resolutions, and only use the stack for placeables.
    pub fn maybe_track<W>(
        &mut self,
        w: &mut W,
        pattern: &'ast ast::Pattern<&'bundle str>,
        exp: &'ast ast::Expression<&'bundle str>,
    ) -> fmt::Result
    where
        R: Borrow<FluentResource>,
        W: fmt::Write,
        M: MemoizerKind,
    {
        if self.traveled.is_empty() {
            self.traveled.push(pattern);
        }
        exp.write(w, self)?;
        if self.dirty {
            w.write_char('{')?;
            exp.write_error(w)?;
            w.write_char('}')
        } else {
            Ok(())
        }
    }

    pub fn track<W>(
        &mut self,
        w: &mut W,
        pattern: &'ast ast::Pattern<&'bundle str>,
        exp: &'ast ast::InlineExpression<&'bundle str>,
    ) -> fmt::Result
    where
        R: Borrow<FluentResource>,
        W: fmt::Write,
        M: MemoizerKind,
    {
        // A cycle revisits the same active AST node, not merely a pattern
        // with equal contents. Distinct terms can have identical patterns
        // and different local arguments.
        if self.traveled.iter().any(|active| std::ptr::eq(*active, pattern)) {
            self.add_error(ResolverError::Cyclic);
            w.write_char('{')?;
            exp.write_error(w)?;
            w.write_char('}')
        } else {
            self.traveled.push(pattern);
            let result = pattern.write(w, self);
            self.traveled.pop();
            result
        }
    }

    pub fn write_ref_error<W>(
        &mut self,
        w: &mut W,
        exp: &ast::InlineExpression<&str>,
    ) -> fmt::Result
    where
        W: fmt::Write,
    {
        self.add_error(exp.into());
        w.write_char('{')?;
        exp.write_error(w)?;
        w.write_char('}')
    }

    /// Resolve a registered function consistently for interpolation and selectors.
    /// None denotes an unknown function; Error denotes a failed known call.
    pub(super) fn resolve_function(
        &mut self,
        id: &'bundle str,
        arguments: &'ast ast::CallArguments<&'bundle str>,
    ) -> Option<FluentValue<'bundle>>
    where
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        if self.dirty {
            return Some(FluentValue::Error);
        }
        let before = self.error_count;
        let (positional, named) = self.get_arguments(Some(arguments));
        if self.dirty || self.error_count != before {
            // Preserve the original diagnostic instead of cascading failures
            // or passing a placeholder into another callback.
            return Some(FluentValue::Error);
        }
        let Some(function) = self.bundle.get_entry_function(id) else {
            self.add_error(ResolverError::Reference(
                super::errors::ReferenceKind::Function { id: id.to_string() },
            ));
            return None;
        };
        if positional.iter().any(|value| matches!(value, FluentValue::Error))
            || named.iter().any(|(_, value)| matches!(value, FluentValue::Error))
        {
            self.add_error(ResolverError::FunctionFailed { id: id.to_string() });
            return Some(FluentValue::Error);
        }
        let result = function(&positional, &named);
        if matches!(result, FluentValue::Error) {
            self.add_error(ResolverError::FunctionFailed { id: id.to_string() });
        }
        Some(result)
    }

    pub fn get_arguments(
        &mut self,
        arguments: Option<&'ast ast::CallArguments<&'bundle str>>,
    ) -> (Vec<FluentValue<'bundle>>, FluentArgs<'bundle>)
    where
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        if let Some(ast::CallArguments { positional, named }) = arguments {
            let positional = positional.iter().map(|expr| expr.resolve(self)).collect();

            let named = named
                .iter()
                .map(|arg| (arg.name.name, arg.value.resolve(self)))
                .collect();

            (positional, named)
        } else {
            (Vec::new(), FluentArgs::new())
        }
    }
}
