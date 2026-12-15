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

/// Maximum active expression frames across referenced patterns and call arguments.
pub const MAX_EXPRESSION_DEPTH: usize = 100;
// Bound active recursive transitions independently of cumulative work.
const MAX_RESOLUTION_DEPTH: usize = 100;

/// Maximum counted resolver steps per formatting operation.
/// This is a work proxy, not a wall-clock or callback execution limit.
pub const MAX_RESOLUTION_STEPS: usize = 4096;

/// Maximum UTF-8 bytes in a formatted pattern or temporary pattern buffer.
/// The same limit bounds the cumulative string argument materialization budget.
pub const MAX_FORMATTED_BYTES: usize = 1024 * 1024;

// Count all known owned string payloads that can be copied by the resolver.
// Opaque custom values are host-owned and cannot be sized through FluentType.
pub(super) fn argument_payload_bytes(value: &FluentValue<'_>) -> usize {
    match value {
        FluentValue::String(value) => value.len(),
        FluentValue::Number(number) => number.options.currency.as_ref().map_or(0, String::len),
        _ => 0,
    }
}

/// A writer that rejects oversized chunks before forwarding or allocating them.
/// Ordinary errors from the underlying writer are not classified as limit errors.
pub(crate) struct BoundedWriter<'a, W> {
    inner: &'a mut W,
    remaining: usize,
    pub(crate) exceeded: bool,
}

impl<'a, W: fmt::Write> BoundedWriter<'a, W> {
    pub(crate) fn new(inner: &'a mut W) -> Self {
        Self::with_limit(inner, MAX_FORMATTED_BYTES)
    }

    pub(crate) fn with_limit(inner: &'a mut W, remaining: usize) -> Self {
        Self {
            inner,
            remaining: remaining.min(MAX_FORMATTED_BYTES),
            exceeded: false,
        }
    }
}

impl<W: fmt::Write> fmt::Write for BoundedWriter<'_, W> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.exceeded || value.len() > self.remaining {
            self.exceeded = true;
            return Err(fmt::Error);
        }
        self.inner.write_str(value)?;
        self.remaining -= value.len();
        Ok(())
    }
}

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
    pub(super) remaining_argument_bytes: usize,
    remaining_diagnostic_bytes: usize,
    pub(crate) output_limit_hit: bool,
    remaining_steps: usize,
    pub(crate) work_limit_hit: bool,
    placeable_limit_hit: bool,
    expression_depth: usize,
    expression_depth_limit_hit: bool,
    depth_limit_hit: bool,
    resolution_depth: usize,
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
            remaining_argument_bytes: MAX_FORMATTED_BYTES,
            remaining_diagnostic_bytes: MAX_FORMATTED_BYTES,
            output_limit_hit: false,
            remaining_steps: MAX_RESOLUTION_STEPS,
            work_limit_hit: false,
            placeable_limit_hit: false,
            expression_depth: 0,
            expression_depth_limit_hit: false,
            depth_limit_hit: false,
            resolution_depth: 0,
            dirty: false,
        }
    }

    pub fn add_error(&mut self, error: ResolverError) {
        self.error_count = self.error_count.saturating_add(1);
        if self.errors.is_some() {
            let bytes = error.payload_bytes();
            if bytes > self.remaining_diagnostic_bytes {
                // The limit diagnostic itself has no owned string payload,
                // so fail_output_limit can safely report it through here.
                self.fail_output_limit();
                return;
            }
            self.remaining_diagnostic_bytes -= bytes;
            if let Some(errors) = self.errors.as_mut() {
                errors.push(error.into());
            }
        }
    }

    pub(crate) fn fail_output_limit(&mut self) {
        self.dirty = true;
        if !self.output_limit_hit {
            self.output_limit_hit = true;
            self.add_error(ResolverError::OutputLimitExceeded {
                max_bytes: MAX_FORMATTED_BYTES,
            });
        }
    }

    pub(super) fn charge_argument_bytes(&mut self, bytes: usize) -> bool {
        if bytes > self.remaining_argument_bytes {
            self.fail_output_limit();
            return false;
        }
        self.remaining_argument_bytes -= bytes;
        true
    }

    /// Count operations that may produce no output and consume no placeable.
    pub(super) fn consume_step(&mut self) -> bool {
        if self.dirty {
            return false;
        }
        if self.remaining_steps == 0 {
            self.dirty = true;
            self.work_limit_hit = true;
            self.add_error(ResolverError::ResolutionLimitExceeded {
                max_steps: MAX_RESOLUTION_STEPS,
            });
            return false;
        }
        self.remaining_steps -= 1;
        true
    }

    /// Every resource limit is fatal for both buffered and streaming output.
    pub(crate) fn limit_hit(&self) -> bool {
        self.output_limit_hit || self.work_limit_hit || self.placeable_limit_hit
            || self.expression_depth_limit_hit || self.depth_limit_hit
    }

    // A reference enters another pattern; argument evaluation can recurse
    // through calls without adding a pattern placeable. Bound their combined
    // active depth and release it on every ordinary return.
    fn enter_resolution(&mut self) -> bool {
        if self.dirty {
            return false;
        }
        if self.resolution_depth == MAX_RESOLUTION_DEPTH {
            self.dirty = true;
            self.depth_limit_hit = true;
            self.add_error(ResolverError::ResolutionDepthExceeded {
                max_depth: MAX_RESOLUTION_DEPTH,
            });
            return false;
        }
        self.resolution_depth += 1;
        true
    }

    fn leave_resolution(&mut self) {
        self.resolution_depth -= 1;
    }

    /// Bound active expression frames independently of total work and placeables.
    /// The closure's normal and error returns both release their frame.
    pub(super) fn with_expression<T>(
        &mut self,
        on_limit: T,
        resolve: impl FnOnce(&mut Self) -> T,
    ) -> T {
        if self.limit_hit() {
            return on_limit;
        }
        if self.expression_depth >= MAX_EXPRESSION_DEPTH {
            self.dirty = true;
            self.expression_depth_limit_hit = true;
            self.add_error(ResolverError::ExpressionDepthLimitExceeded {
                max_depth: MAX_EXPRESSION_DEPTH,
            });
            return on_limit;
        }
        self.expression_depth += 1;
        let result = resolve(self);
        self.expression_depth -= 1;
        result
    }

    /// Charge both pattern and nested inline placeables to the same budget.
    /// After exhaustion, do not increment again or emit duplicate errors.
    pub(super) fn consume_placeable(&mut self) -> bool {
        if self.dirty {
            return false;
        }
        if self.placeables >= MAX_PLACEABLES {
            self.dirty = true;
            self.placeable_limit_hit = true;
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
        if self.limit_hit() {
            return Ok(());
        }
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
        if self
            .traveled
            .iter()
            .any(|active| std::ptr::eq(*active, pattern))
        {
            self.add_error(ResolverError::Cyclic);
            w.write_char('{')?;
            exp.write_error(w)?;
            w.write_char('}')
        } else {
            if !self.enter_resolution() {
                return Ok(());
            }
            self.traveled.push(pattern);
            let result = pattern.write(w, self);
            self.traveled.pop();
            self.leave_resolution();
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

    /// Apply a custom formatter at most once, then guard the actual fallback.
    pub(super) fn write_value<W: fmt::Write>(
        &mut self,
        w: &mut W,
        value: &FluentValue<'_>,
    ) -> fmt::Result
    where
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        if let Some(formatter) = self.bundle.formatter
            && let Some(formatted) = formatter(value, &self.bundle.intls)
        {
            return w.write_str(&formatted);
        }
        if matches!(value, FluentValue::Number(number) if number.exceeds_string_output_limit()) {
            self.fail_output_limit();
            return Ok(());
        }
        value.write_without_formatter(w, self)
    }

    // Raw bundles accept host-defined Fluent values as well as the checked
    // UI facade. Never forward non-finite numbers into another callback.
    fn reject_nonfinite_number(&mut self, value: &FluentValue<'_>) -> bool {
        if matches!(value, FluentValue::Number(number) if !number.value.is_finite()) {
            self.add_error(ResolverError::InvalidNumber);
            true
        } else {
            false
        }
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
        if !self.consume_step() {
            return Some(FluentValue::Error);
        }
        // Resolve the callee first: an unknown function cannot cause side
        // effects through evaluation of its arguments.
        let Some(function) = self.bundle.get_entry_function(id) else {
            self.add_error(ResolverError::Reference(
                super::errors::ReferenceKind::Function { id: id.to_string() },
            ));
            return None;
        };
        let before = self.error_count;
        let (positional, named) = self.get_arguments(Some(arguments));
        if self.dirty || self.error_count != before {
            // Preserve the original diagnostic instead of cascading failures
            // or passing a placeholder into another callback.
            return Some(FluentValue::Error);
        }
        if positional
            .iter()
            .any(|value| matches!(value, FluentValue::Error))
            || named
                .iter()
                .any(|(_, value)| matches!(value, FluentValue::Error))
        {
            self.add_error(ResolverError::FunctionFailed { id: id.to_string() });
            return Some(FluentValue::Error);
        }
        let result = function(&positional, &named);
        if matches!(result, FluentValue::Error | FluentValue::None) {
            self.add_error(ResolverError::FunctionFailed { id: id.to_string() });
            return Some(FluentValue::Error);
        }
        if self.reject_nonfinite_number(&result) {
            return Some(FluentValue::Error);
        }
        if !self.charge_argument_bytes(argument_payload_bytes(&result)) {
            return Some(FluentValue::Error);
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
        if arguments.is_none() {
            return (Vec::new(), FluentArgs::new());
        }
        if !self.enter_resolution() {
            return (Vec::new(), FluentArgs::new());
        }
        let result = self.get_arguments_inner(arguments);
        self.leave_resolution();
        result
    }

    fn get_arguments_inner(
        &mut self,
        arguments: Option<&'ast ast::CallArguments<&'bundle str>>,
    ) -> (Vec<FluentValue<'bundle>>, FluentArgs<'bundle>)
    where
        R: Borrow<FluentResource>,
        M: MemoizerKind,
    {
        if let Some(ast::CallArguments { positional, named }) = arguments {
            let mut resolved_positional = Vec::new();
            let mut resolved_named = FluentArgs::new();
            let before = self.error_count;
            for expr in positional {
                if !self.consume_step() {
                    return (resolved_positional, resolved_named);
                }
                let value = expr.resolve(self);
                let failed = matches!(value, FluentValue::Error)
                    || self.reject_nonfinite_number(&value);
                resolved_positional.push(value);
                if failed || self.dirty || self.error_count != before {
                    return (resolved_positional, resolved_named);
                }
            }
            for arg in named {
                if !self.consume_step() {
                    break;
                }
                let value = arg.value.resolve(self);
                let failed = matches!(value, FluentValue::Error)
                    || self.reject_nonfinite_number(&value);
                resolved_named.set(arg.name.name, value);
                if failed || self.dirty || self.error_count != before {
                    break;
                }
            }
            (resolved_positional, resolved_named)
        } else {
            (Vec::new(), FluentArgs::new())
        }
    }
}
