use super::{AstFinding, Severity, is_test_item};

mod blocking_helpers;
pub(super) use blocking_helpers::imports_possible_root_shadow;
mod client_builds;
mod json_copy;
mod json_digest;
mod json_size;
mod linear_lookup;
mod logic;
mod object_reads;
mod sort_keys;
mod stream_limits;
use crate::catalog::rule::*;
pub(super) use crate::syntax::{
    conditional_attributes, expression_attributes, statement_attributes,
};
#[cfg(test)]
pub(in crate::hygiene) use logic::{
    cached_predecessor_pair, cached_predecessor_return, select_cached_predecessor_effect,
};
#[cfg(test)]
pub(in crate::hygiene) use logic::{is_state_effect_source, validation_success_fallback};
#[cfg(test)]
pub(in crate::hygiene) use logic::{ordered_state_effect_rule, select_ordered_state_effect};
#[cfg(test)]
pub(in crate::hygiene) use logic::{result_spawn, singly_joined_handle};
pub(in crate::hygiene) use logic::{stale_validation_pair, validation_result_replacement};
use std::collections::BTreeSet;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    BinOp, Expr, ExprCall, ExprForLoop, ExprIf, ExprLoop, ExprMethodCall, ExprPath, ExprWhile,
    FnArg, GenericArgument, GenericParam, Lit, Member, Meta, Path, PathArguments, ReturnType,
    Signature, Token, Type, TypeParamBound, TypePath, UnOp, WherePredicate,
};

pub(in crate::hygiene) type EvidenceSpans =
    (proc_macro2::Span, proc_macro2::Span, proc_macro2::Span);

fn root_import(tree: &syn::UseTree, module: &str, symbol: &str) -> bool {
    let syn::UseTree::Path(path) = tree else {
        return false;
    };
    if path.ident != module {
        return false;
    }
    match &*path.tree {
        syn::UseTree::Name(name) => name.ident == symbol,
        syn::UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| matches!(item, syn::UseTree::Name(name) if name.ident == symbol)),
        _ => false,
    }
}

pub(super) fn scan_observed(
    path: &std::path::Path,
    file: &syn::File,
    lines: &[crate::source::SourceLine<'_>],
    query_rules: bool,
    observe_occurrences: bool,
    retained_storage_spawn: Option<(usize, usize)>,
) -> (
    Vec<AstFinding>,
    Vec<(usize, &'static str, Option<EvidenceSpans>)>,
) {
    let mut visitor = RustPatternVisitor {
        source_lines: lines,
        query_rules,
        retained_storage_spawn,
        observations: observe_occurrences.then(Vec::new),
        ..RustPatternVisitor::default()
    };
    visitor.visit_file(file);
    for line in sort_keys::scan(file) {
        visitor.add(
            line,
            RUST_ALLOCATING_SORT_KEY,
            "String Conversion in a File-Local Sort Key Helper",
            Severity::Medium,
            "A direct sort key uses a private file-local helper returning a String conversion or a flat tuple containing one. Ordinary sorting can invoke the helper and allocate its keys repeatedly.",
            "Review comparing borrowed keys or caching the key when it preserves ordering, tie stability, comparison effects and memory requirements.",
        );
    }

    for line in blocking_helpers::direct_imported_calls(file, lines) {
        visitor.add(
            line,
            BLOCKING_IO_IN_ASYNC,
            "Imported Blocking I/O in Async Code",
            Severity::High,
            "A direct async function or method calls synchronous filesystem I/O through an explicit root std::fs module import. The operation runs on the thread polling the future unless independently offloaded.",
            "Review the executing thread and operation size; use tokio::fs or an appropriate blocking executor when needed. Preserve error, cleanup and cancellation semantics.",
        );
    }
    for line in client_builds::scan(file, lines) {
        visitor.add(
            line,
            ANTI_SWALLOW,
            "Configured HTTP Client Build Error Replaced by Default",
            Severity::Medium,
            "An explicitly configured reqwest client builder uses build().unwrap_or_default(). If construction fails and a default client is created instead, the requested timeout or redirect controls are lost without reporting the error.",
            "Review the construction error and propagate it rather than silently replacing the configured client. Preserve timeout, redirect and initialization behavior; do not infer that construction has failed in production.",
        );
    }
    report_defaulted_file_reads(&mut visitor, file, lines, false);
    for observation in blocking_helpers::scan(file, lines) {
        let (rule, name) = match observation.context {
            blocking_helpers::Context::Async => {
                (BLOCKING_IO_IN_ASYNC, "Blocking File Helper in Async Code")
            }
            blocking_helpers::Context::Drop => {
                (RUST_DROP_BLOCKING, "Blocking File Helper in Destructor")
            }
        };
        visitor.add(
            observation.line, rule, name, Severity::High,
            format!("The directly called private synchronous helper '{}' performs standard filesystem I/O in the same file. The call may block the current thread.", observation.helper),
            "Move blocking work to an appropriate blocking executor or an explicit asynchronous cleanup path; review caller and cancellation semantics before changing behavior.",
        );
    }
    let json = json_digest::scan(file, lines);
    for line in json.direct_digests {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Materialized Only for a SHA-256 Digest",
            Severity::Medium,
            "A qualified serde_json::to_vec result is immediately consumed by a SHA-256 digest at the visible return boundary. The encoded bytes are materialized even though only the digest is retained.",
            "Consider serializing the same value and JSON representation into a writer that updates SHA-256 incrementally, then finalize only after successful serialization. Verify byte-identical digests, error behavior and any canonical serialization/ordering contract. Keep a buffer if its bytes are independently required.",
        );
    }
    for line in json.inline_stateful {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Materialized Only for a SHA-256 Digest",
            Severity::Medium,
            "A qualified serde_json::to_vec result is passed directly to a fresh SHA-256 hasher's update, followed by finalization at the return boundary. The encoded bytes are materialized even though only the digest is retained.",
            "Consider streaming the same serialization into the fresh hasher, preserving any domain prefix and finalizing only after successful serialization. Verify exact bytes, error behavior and the canonical digest contract.",
        );
    }
    for line in json.named_digests {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Materialized Only for a SHA-256 Digest",
            Severity::Medium,
            "A qualified serde_json::to_vec result has one modeled local use in a SHA-256 digest whose output is bound and formatted at the adjacent return boundary. The encoded bytes are materialized even though only the digest is retained.",
            "Consider serializing the same value and JSON representation into a writer that updates SHA-256 incrementally, then finalize only after successful serialization. Verify byte-identical digests, error behavior and any canonical serialization/ordering contract.",
        );
    }
    for line in json.local_digests {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Materialized Only for a SHA-256 Digest",
            Severity::Medium,
            "A qualified serde_json::to_vec result has one modeled shared-borrow use in a private file-local helper whose body hashes and hex-encodes the bytes. The encoded bytes are materialized even though only the digest is retained.",
            "Consider streaming the same serialization into the hasher rather than allocating the intermediate JSON bytes. Preserve exact digest formatting, serialized bytes, serialization error behavior and all other helper callers.",
        );
    }
    for line in json.stateful {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Materialized Only for a SHA-256 Digest",
            Severity::Medium,
            "A qualified serde_json::to_vec result has one modeled local use in a stateful SHA-256 update followed by digest finalization. The encoded bytes are materialized even though only the digest is retained.",
            "Consider streaming the same serialization into the fresh hasher, preserving any domain prefix and finalizing only after successful serialization. Verify exact bytes, error behavior and the canonical digest contract.",
        );
    }
    for line in json.fingerprints {
        visitor.add(
            line,
            ANTI_SWALLOW,
            "Serialization Failure Replaced by Ordinary Fingerprint",
            Severity::Medium,
            "A qualified serde_json::to_vec error is replaced with empty bytes, then the only modeled use borrows those bytes into an imported ProjectHash fingerprint returned as hex. If encoding fails, unrelated failed inputs receive the same ordinary fingerprint.",
            "Review whether the concrete serialization can fail. Preserve the error or return an explicitly rejected fingerprint state; verify callers do not accept failed encodings as valid identities.",
        );
    }
    for (line, encoding) in json.counts {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Retained Only for a Checked Byte Count",
            Severity::Medium,
            match encoding {
                json_size::Encoding::Vec => "A named serde_json::to_vec result is only read by len() before a checked u64 conversion. The buffer itself is not consumed.",
                json_size::Encoding::String => "A named serde_json::to_string result is only read by len() before a checked u64 conversion. The encoded text itself is not consumed.",
            },
            "Review counting serialization through a writer. Preserve exact byte count, serialization failures and checked integer conversion errors.",
        );
    }
    for (line, encoding) in json.cast_guards {
        visitor.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "JSON Buffer Retained Only for a Size Guard",
            Severity::Medium,
            match encoding {
                json_size::Encoding::Vec => "A named serde_json::to_vec buffer has one modeled len() use, cast to u64 for an adjacent returning field-limit guard. The encoded bytes are not otherwise consumed in the bounded visible scope.",
                json_size::Encoding::String => "A named serde_json::to_string buffer has one modeled len() use, cast to u64 for an adjacent returning field-limit guard. The encoded text is not otherwise consumed in the bounded visible scope.",
            },
            "Review counting or limit-aware serialization through a writer instead of materializing the full document. Preserve serialization errors, integer conversion behavior, the exact byte rule and other validation behavior.",
        );
    }
    for line in stream_limits::imported_file_preflights(file, lines) {
        visitor.report_metadata_full_read(line);
    }
    for line in object_reads::scan(path, file, lines) {
        visitor.add(
            line,
            RUST_FULL_STREAM_BUFFER,
            "Whole Object Store Body Materialized Without a Read Budget",
            Severity::Medium,
            "An explicitly typed RusToK StorageRuntime field performs an unrestricted ObjectStore get followed by GetResult::bytes. The entire returned object is materialized before the caller can reject its length or verify its digest.",
            "Review an expected-size or independent maximum before consumption and enforce it while streaming chunks. Preserve the exact object version, integrity, allocation and storage error semantics; keep whole reads when an enforceable independent bound exists.",
        );
    }
    (visitor.findings, visitor.observations.unwrap_or_default())
}

// Build scripts deliberately do not receive the complete production rule
// set. A failed input read transformed into a published empty asset is the
// same I/O classification issue in either execution context.
pub(super) fn scan_build_io(
    file: &syn::File,
    lines: &[crate::source::SourceLine<'_>],
    observe_occurrences: bool,
) -> (
    Vec<AstFinding>,
    Vec<(usize, &'static str, Option<EvidenceSpans>)>,
) {
    let mut visitor = RustPatternVisitor {
        source_lines: lines,
        observations: observe_occurrences.then(Vec::new),
        ..RustPatternVisitor::default()
    };
    report_defaulted_file_reads(&mut visitor, file, lines, true);
    (visitor.findings, visitor.observations.unwrap_or_default())
}

fn report_defaulted_file_reads(
    visitor: &mut RustPatternVisitor<'_>,
    file: &syn::File,
    lines: &[crate::source::SourceLine<'_>],
    trace_writes: bool,
) {
    let observations = blocking_helpers::defaulted_file_reads(file, lines);
    let writes = if trace_writes && lines.iter().any(|line| line.syntax.contains("write")) {
        blocking_helpers::defaulted_write_origins(file, &observations).0
    } else {
        Vec::new()
    };
    for line in observations {
        let mut message = "A standard filesystem read or read_to_string immediately uses unwrap_or_default(). Missing or unreadable input (and invalid UTF-8 in read_to_string) is indistinguishable from an empty file.".to_owned();
        if let Some((_, sink)) = writes.iter().find(|(origin, _)| *origin == line) {
            message = format!(
                "{message} The same defaulted buffer reaches a standard filesystem write at line {sink}."
            );
        }
        visitor.add(
            line,
            RUST_IO_ERROR_DISCARDED,
            "Filesystem Read Error Replaced by Empty Data",
            Severity::Medium,
            message,
            "Review whether absence alone permits empty content. Propagate other I/O errors or explicitly handle the expected error kind; do not publish an empty derived artifact on a failed required read.",
        );
    }
}

#[derive(Default)]
struct RustPatternVisitor<'a> {
    findings: Vec<AstFinding>,
    // Only explicit parity observation consumes these pre-deduplication
    // records; the normal finding path retains no occurrence buffer.
    observations: Option<Vec<(usize, &'static str, Option<EvidenceSpans>)>>,
    reported: BTreeSet<(usize, &'static str)>,
    replacement_runs: BTreeSet<(usize, usize)>,
    source_lines: &'a [crate::source::SourceLine<'a>],
    loop_depth: usize,
    query_rules: bool,
    retained_storage_spawn: Option<(usize, usize)>,
    async_context: bool,
    transaction: TransactionEvidence,
}

#[derive(Default)]
struct TransactionEvidence {
    active: bool,
    transaction: bool,
    publications: Vec<usize>,
}

pub(super) fn conditional_expression(mut expr: &Expr) -> bool {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return true;
        }
        // Transparent wrappers can carry an outer attribute themselves.
        // Do not enter call arguments, branches or deferred bodies.
        expr = match expr {
            Expr::Paren(value) => &value.expr,
            Expr::Group(value) => &value.expr,
            Expr::Await(value) => &value.base,
            Expr::Try(value) => &value.expr,
            Expr::Return(value) => match value.expr.as_deref() {
                Some(value) => value,
                None => return false,
            },
            _ => return false,
        };
    }
}

pub(super) fn conditional_statement(statement: &syn::Stmt) -> bool {
    conditional_attributes(statement_attributes(statement))
        || match statement {
            syn::Stmt::Local(local) => local
                .init
                .as_ref()
                .is_some_and(|init| conditional_expression(&init.expr)),
            syn::Stmt::Expr(expr, _) => conditional_expression(expr),
            _ => false,
        }
}

impl RustPatternVisitor<'_> {
    // Preserve the precise primary anchor for migration comparison without
    // changing the public line-based finding or its deduplication policy.
    fn add_at(
        &mut self,
        spans: EvidenceSpans,
        contract: crate::hygiene::flow_diagnostics::Contract,
    ) {
        let line = spans.0.start().line;
        if line == 0 {
            return;
        }
        self.add(
            line,
            contract.rule,
            contract.name,
            contract.severity,
            contract.message,
            contract.fix,
        );
        if let Some(observation) = self
            .observations
            .as_mut()
            .and_then(|items| items.last_mut())
        {
            observation.2 = Some(spans);
        }
    }

    fn add(
        &mut self,
        line: usize,
        pattern_id: crate::catalog::Rule,
        rule_name: &'static str,
        severity: Severity,
        message: impl Into<String>,
        suggested_fix: impl Into<String>,
    ) {
        if line == 0 {
            return;
        }
        if let Some(observations) = &mut self.observations {
            observations.push((line, pattern_id.id(), None));
        }
        if !self.reported.insert((line, pattern_id.id())) {
            return;
        }
        self.findings.push(AstFinding {
            line,
            pattern_id,
            rule_name,
            severity,
            message: message.into(),
            suggested_fix: suggested_fix.into(),
        });
    }

    fn finish_transaction_scope(&mut self, outer: TransactionEvidence) {
        let scope = std::mem::replace(&mut self.transaction, outer);
        if scope.transaction {
            for line in scope.publications {
                self.add(line, OUTBOX_DETACHED, "Transactional Outbox Decoupling", Severity::High,
                    "Direct publication in a function with transaction evidence. Verify which mutation the event represents.",
                    "Write events for the mutation through the owner outbox in the same transaction.");
            }
        }
    }

    fn check_boolean_arguments(&mut self, args: &Punctuated<Expr, Token![,]>) {
        let mut previous = false;
        for argument in args {
            let boolean = matches!(strip_parens(argument), Expr::Lit(value) if matches!(&value.lit, Lit::Bool(_)));
            if previous && boolean {
                self.add(
                    argument.span().start().line,
                    RUST_BOOLEAN_PARAMETER_TRAP,
                    "Adjacent Positional Boolean Literals",
                    Severity::Medium,
                    "Adjacent boolean literals at a call site hide the meaning of multiple operation modes.",
                    "Review the API contract; use named options or domain enums when the flags express independent choices or mutually exclusive modes. Keep obvious predicates when the call is already clear.",
                );
                return;
            }
            previous = boolean;
        }
    }

    fn check_async_mutex(&mut self, signature: &Signature, block: &syn::Block) {
        if signature.asyncness.is_none() {
            return;
        }
        let Some(inspection) = tail_inspection(block) else {
            return;
        };
        let Expr::Await(awaited) = strip_parens(&inspection.receiver) else {
            return;
        };
        let Expr::MethodCall(lock) = strip_parens(&awaited.base) else {
            return;
        };
        if lock.method != "lock" || !lock.args.is_empty() || lock.turbofish.is_some() {
            return;
        }
        let Expr::Path(receiver) = strip_parens(&lock.receiver) else {
            return;
        };
        if receiver.qself.is_some() {
            return;
        }
        let typed_mutex = signature.inputs.iter().any(|argument| {
            let FnArg::Typed(argument) = argument else {
                return false;
            };
            let Some(binding) = plain_binding(&argument.pat) else {
                return false;
            };
            receiver.path.is_ident(binding) && tokio_mutex_type(&argument.ty)
        });
        if typed_mutex {
            self.report_short_async_lock(inspection.span().start().line);
        }
    }

    fn report_async_spin(&mut self, line: usize) {
        self.add(
            line,
            RUST_ASYNC_BUSY_WAIT,
            "Busy Wait in Async Body",
            Severity::High,
            "An async loop has an empty or spin_loop-only body. The loop body cannot suspend cooperatively; a while condition or another thread may nevertheless make the loop terminate.",
            "Use an async notification, channel, timer, or another appropriate waiting primitive. Keep deliberate short spinning only with a justified bound and an appropriate execution context.",
        );
    }

    fn check_input_independent_contract(&mut self, signature: &Signature, block: &syn::Block) {
        if !explicitly_ignored_inputs(signature) {
            return;
        }
        let name = signature.ident.to_string();
        let line = signature.ident.span().start().line;
        if predicate_method_name(&name)
            && boolean_return(&signature.output)
            && constant_boolean_tail(block)
        {
            self.add(
                line,
                RUST_CONSTANT_VALIDATION,
                "Validation Predicate Ignores Inputs",
                Severity::High,
                "A validation- or admission-shaped function with a bool return ignores every explicit input and returns a literal boolean without visible checks.",
                "Verify the real validation or admission contract. Implement the required checks, or document the deliberate constant policy. Do not infer authorization from the function name alone.",
            );
        }
        if lookup_method_name(&name) && empty_lookup_tail(&signature.output, block) {
            self.add(
                line,
                RUST_EMPTY_LOOKUP_CONTRACT,
                "Lookup Ignores Inputs and Returns Empty Result",
                Severity::Medium,
                "A lookup-shaped function ignores its explicit inputs and unconditionally returns None or an empty Vec without a visible lookup.",
                "Review the owner contract. Implement the actual lookup or make an intentional empty provider explicit. Do not confuse a stub with an authoritative missing record.",
            );
        }
    }

    fn report_ignored_argument_success(&mut self, line: usize) {
        self.add(
            line,
            RUST_IGNORED_ARGUMENT_SUCCESS,
            "Unused Operation Input With Unconditional Success",
            Severity::Medium,
            "A function with a conventional Result<(), E> return type ignores all explicit operation inputs and has only Ok(()) as its body. No operation or validation is visible.",
            "Review whether this is a deliberate no-op implementation. Implement required behavior and propagate failures, or make the no-op contract explicit at the owning boundary.",
        );
    }

    fn report_immediate_assume_init(&mut self, line: usize) {
        self.add(
            line,
            RUST_MAYBEUNINIT_PROOF,
            "Fresh Uninitialized Storage Assumed Initialized",
            Severity::High,
            "A conventional MaybeUninit::uninit constructor is immediately followed by an assume_init operation, with no intervening initialization visible. A target that requires initialized bytes cannot satisfy this contract.",
            "Initialize the value using a safe constructor, or prove complete validity before assuming initialization. Do not infer that a zero-sized or otherwise special target makes unrelated types valid.",
        );
    }

    fn check_http_length_preflight(&mut self, signature: &syn::Signature, block: &syn::Block) {
        if let Some(line) = stream_limits::http_length_preflight(signature, block) {
            self.add(
                line,
                RUST_HTTP_FULL_BODY_BUFFER,
                "HTTP Content-Length Preflight Before Whole-Body Read",
                Severity::Medium,
                "A Content-Length size check precedes a whole-body read of the same explicitly typed reqwest response. An unknown body length passes the preflight; bytes, text or json may accumulate the entire body before a later check.",
                "Enforce the byte budget while streaming chunks, or establish an independent enforceable response size limit. Preserve status, decoding and error semantics.",
            );
        }
    }

    fn report_metadata_full_read(&mut self, line: usize) {
        self.add(
            line,
            RUST_FULL_STREAM_BUFFER,
            "File Size Preflight Before Whole-File Read",
            Severity::Medium,
            "A metadata size check precedes a whole-file read on the same visible path. The read itself has no byte limit; metadata does not bound bytes read later.",
            "Review an enforceable byte budget on the opened reader. Preserve errors, decoding and independently established immutable-input bounds.",
        );
    }

    fn report_full_stream_buffer(&mut self, line: usize) {
        self.add(
            line,
            RUST_FULL_STREAM_BUFFER,
            "Direct File or Socket Read Until EOF",
            Severity::Medium,
            "A freshly opened standard/Tokio file or connected TCP stream is immediately read to end or into a String. No byte limit is visible in this reader expression, and a socket may never reach EOF.",
            "For potentially untrusted or large inputs, enforce an explicit byte budget and an appropriate deadline while reading. Preserve framing, partial-read errors and any separately proven size limits.",
        );
    }

    fn report_intermediate_collect(&mut self, line: usize) {
        self.add(
            line,
            RUST_INTERMEDIATE_COLLECT,
            "Temporary Vec Collected Before Immediate Consumption",
            Severity::Medium,
            "An explicit collect::<Vec<_>>() is immediately consumed or inspected without a named collection. Materialization can allocate and retain elements that an iterator consumer could process directly.",
            "Consider using the original iterator or a direct iterator consumer. Preserve evaluation order, eager execution, destructor timing, and ownership semantics; retain the Vec when those properties are intentional.",
        );
    }

    fn report_blocking_task_cancellation(&mut self, line: usize) {
        self.add(
            line,
            RUST_BLOCKING_TASK_CANCELLATION,
            "Blocking Task Cancellation Boundary",
            Severity::High,
            "A qualified Tokio spawn_blocking handle is immediately aborted or passed by value into a timeout. Once the closure has started, cancelling the handle or timing out its waiter does not stop the closure.",
            "Preserve ownership and observation of task completion, use cooperative cancellation when supported, and reconcile any side effects. Do not treat timeout as proof the blocking work stopped.",
        );
    }

    fn report_redundant_refcell(&mut self, line: usize) {
        self.add(
            line,
            RUST_REDUNDANT_REFCELL,
            "RefCell Immediately Consumed",
            Severity::Medium,
            "A new RefCell is immediately consumed through into_inner, with no intervening borrow or mutation through a shared reference.",
            "Consider using the original value directly. Preserve any explicit type or lifetime constraints and retain interior mutability where it is actually used.",
        );
    }

    fn report_short_async_lock(&mut self, line: usize) {
        self.add(
            line,
            RUST_ASYNC_MUTEX_OVERUSE,
            "Async Mutex Used for Immediate Scalar Inspection",
            Severity::Medium,
            "An explicitly spelled Tokio Mutex guard is acquired and immediately inspected with len or is_empty. No suspension is visible between acquisition and this inspection; other lock users and contention are unknown.",
            "Review whether a short synchronous critical section is appropriate for the entire shared resource. Preserve async locking when another user needs to await while holding a guard, or contention makes blocking unsuitable.",
        );
    }

    fn check_string_dispatch(&mut self, signature: &Signature, block: &syn::Block) {
        let [syn::Stmt::Expr(Expr::Match(dispatch), None)] = block.stmts.as_slice() else {
            return;
        };
        let Expr::Path(receiver) = strip_parens(&dispatch.expr) else {
            return;
        };
        if receiver.qself.is_some()
            || !signature.inputs.iter().any(|argument| {
                let FnArg::Typed(argument) = argument else {
                    return false;
                };
                let Some(binding) = plain_binding(&argument.pat) else {
                    return false;
                };
                receiver.path.is_ident(binding) && borrowed_str(&argument.ty)
            })
        {
            return;
        }
        let mut alternatives = BTreeSet::new();
        let mut fallback = false;
        for arm in &dispatch.arms {
            if !arm.attrs.is_empty() {
                return;
            }
            match &arm.pat {
                syn::Pat::Lit(value) => {
                    let Lit::Str(value) = &value.lit else {
                        return;
                    };
                    alternatives.insert(value.value());
                }
                syn::Pat::Wild(_) => fallback = true,
                _ => return,
            }
        }
        if fallback && alternatives.len() >= 3 {
            self.add(
                dispatch.span().start().line,
                RUST_STRINGLY_TYPED_API,
                "String Parameter Dispatches Finite Alternatives",
                Severity::Medium,
                "A private function dispatches a borrowed string parameter across at least three literal alternatives and a wildcard. This may encode a finite domain or operation mode as unvalidated text.",
                "Consider an enum or validated newtype for a genuine closed domain. Keep string matching at parsing, protocol, command, and external input boundaries.",
            );
        }
    }

    fn check_borrowed_conversion(&mut self, call: &ExprMethodCall) {
        if !call.args.is_empty() || call.turbofish.is_some() {
            return;
        }
        match call.method.to_string().as_str() {
            "clone" => self.add(
                call.span().start().line,
                RUST_UNNECESSARY_CLONE,
                "Owned Clone Immediately Borrowed",
                Severity::Medium,
                "A cloned value is immediately borrowed or inspected through a read-only view. This may copy an owned value only to pass or inspect a reference; receiver types and aliasing requirements are not resolved, so verify the callee contract. Rc/Arc clones are shallow reference-count operations and may be intentional.",
                "If the callee only reads the original value and no independent snapshot is required, pass a borrow of the original. Keep the clone when it is needed to break an aliasing conflict, create a snapshot, or transfer independent ownership.",
            ),
            "to_owned" | "to_vec" => self.add(
                call.span().start().line,
                RUST_UNNECESSARY_OWNED_CONVERSION,
                "Owned Conversion Immediately Borrowed",
                Severity::Medium,
                "An owned conversion is immediately borrowed or inspected through a read-only view. This can allocate or copy data without extending its useful lifetime; verify that the original borrowed representation satisfies the callee contract.",
                "Keep the borrowed representation through read-only work. Convert to owned data only when it must be retained, mutated independently, or transferred; preserve the conversion when that ownership boundary is real.",
            ),
            _ => {}
        }
    }

    fn report_selected_json_clone(&mut self, line: usize) {
        self.add(
            line,
            RUST_ZERO_COPY_OPPORTUNITY,
            "Selected JSON Cloned Before Deserialization",
            Severity::Medium,
            "A literal JSON field is selected from a local value and cloned, or the same whole value is cloned as the missing-field fallback, before qualified serde_json::from_value consumes the temporary.",
            "Review decoding the selected borrowed field or the borrowed whole value when absent. Preserve present null/invalid values as errors rather than falling back, and compare the custom Deserialize visitor and error behavior.",
        );
    }

    fn check_zero_copy_deserialization(&mut self, signature: &Signature) {
        let owned_parameters = owned_deserialization_type_parameters(signature);
        if owned_parameters.is_empty() {
            return;
        }

        let ReturnType::Type(_, output) = &signature.output else {
            return;
        };
        let mut returned_parameter = TypeParameterUseVisitor {
            candidates: &owned_parameters,
            found: false,
        };
        returned_parameter.visit_type(output);
        if !returned_parameter.found {
            return;
        }

        let has_borrowed_input = signature.inputs.iter().any(|argument| {
            // The concrete type of self belongs to the enclosing impl and is not resolved here.
            let FnArg::Typed(argument) = argument else {
                return false;
            };
            let mut visitor = BorrowedInputVisitor::default();
            visitor.visit_type(&argument.ty);
            visitor.found
        });
        if !has_borrowed_input {
            return;
        }

        self.add(
            signature.span().start().line,
            RUST_ZERO_COPY_OPPORTUNITY,
            "Owned Deserialization Bound on Borrowed Input",
            Severity::Medium,
            "A returned generic type is constrained by DeserializeOwned (or an equivalent higher-ranked Deserialize bound) even though the function accepts immutable borrowed text or bytes. This forces owned deserialization where the output may be able to borrow from the input; the format and lifetime contract are not resolved.",
            "If the returned value may safely borrow from the input, introduce an input lifetime and use T: Deserialize<'de> with the input tied to 'de. Keep DeserializeOwned when the result must outlive the input, the format requires owned transformation, or the API deliberately guarantees independent ownership.",
        );
    }

    fn check_boxed_collection(&mut self, call: &ExprCall) {
        let Expr::Path(function) = call.func.as_ref() else {
            return;
        };
        if !is_box_new(&function.path) {
            return;
        }
        let Some(value) = call.args.first() else {
            return;
        };
        if !is_heap_collection_constructor(value) {
            return;
        }
        self.add(
            call.span().start().line,
            RUST_UNNECESSARY_BOXING,
            "Box Adds Indirection Around an Already Heap-Backed Collection",
            Severity::Medium,
            "Box::new directly wraps a Vec/String constructor. The collection already owns heap storage, so this can add an outer allocation and pointer indirection. Confirm that stable address, recursive layout, or an explicit API boundary does not require the Box.",
            "Prefer the Vec or String directly unless the outer allocation is required for recursive types, pinning/address stability, dynamic dispatch, or a deliberate representation contract.",
        );
    }

    fn check_alignment(&mut self, attributes: &[syn::Attribute]) {
        for attribute in attributes {
            if !attribute.path().is_ident("repr") {
                continue;
            }
            let Ok(metas) =
                attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                continue;
            };
            for meta in metas {
                let Meta::List(list) = meta else { continue };
                if !list.path.is_ident("align") {
                    continue;
                }
                let Ok(alignment) = list.parse_args::<syn::LitInt>() else {
                    continue;
                };
                let Ok(bytes) = alignment.base10_parse::<u64>() else {
                    continue;
                };
                if bytes >= 64 && bytes.is_power_of_two() {
                    self.add(
                        list.span().start().line,
                        RUST_OVERALIGNMENT,
                        "Explicit Large Alignment",
                        Severity::Medium,
                        format!("Explicit repr(align({bytes})) requests a large minimum alignment. Review its ABI or measured workload rationale; actual padding and cache-line behavior are not known."),
                        "Keep explicit alignment when required by ABI, hardware, or measured contention. Otherwise prefer natural alignment after checking target layout and representative performance.",
                    );
                }
            }
        }
    }

    fn report_reference_counting(&mut self, line: usize, owner: &str) {
        self.add(
            line,
            RUST_REFERENCE_COUNTING_OVERUSE,
            "Reference-Counted Value Used Only Through Read Views",
            Severity::Medium,
            format!("A new {owner} is only inspected through narrow read-only methods in the visible expression or block. No shared ownership is evident in those uses; type identity and indirect ownership requirements are not resolved."),
            "Consider a directly owned value or a borrow when no shared lifetime is needed. Keep reference counting for real shared ownership, API representation, or required address stability.",
        );
    }

    fn has_nearby_safety_comment(&self, line: usize, end_line: usize) -> bool {
        let index = line.saturating_sub(1);
        if self
            .source_lines
            .get(index)
            .is_some_and(|source_line| has_safety_rationale_marker(source_line.comment))
        {
            return true;
        }
        let end = index.min(self.source_lines.len());
        for source_line in self.source_lines[end.saturating_sub(3)..end].iter().rev() {
            if !source_line.code.trim().is_empty() {
                break;
            }
            if has_safety_rationale_marker(source_line.comment) {
                return true;
            }
        }

        // Do not borrow a rationale from the next block or statement.
        let start = line.min(self.source_lines.len());
        let end = line
            .saturating_add(3)
            .min(end_line)
            .min(self.source_lines.len());
        for source_line in &self.source_lines[start..end.max(start)] {
            if has_safety_rationale_marker(source_line.comment) {
                return true;
            }
            if !source_line.code.trim().is_empty() {
                break;
            }
        }
        false
    }
}

impl<'ast> Visit<'ast> for RustPatternVisitor<'_> {
    fn visit_expr(&mut self, expression: &'ast Expr) {
        if !is_test_item(expression_attributes(expression)) {
            visit::visit_expr(self, expression);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let name = item.ident.to_string();
        if is_test_item(&item.attrs) || name == "test" || name == "tests" {
            return;
        }
        visit::visit_item_mod(self, item);
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if is_test_item(&item.attrs) {
            return;
        }
        let loop_depth = self.loop_depth;
        let async_context = self.async_context;
        self.loop_depth = 0;
        self.async_context = item.sig.asyncness.is_some();
        self.check_async_mutex(&item.sig, &item.block);
        self.check_http_length_preflight(&item.sig, &item.block);
        if let Some(line) = json_option_clone_before_shape_filter(&item.sig, &item.block) {
            self.add(
                line,
                RUST_CLONE_BEFORE_FILTER,
                "Borrowed JSON Cloned Before Shape Filter",
                Severity::Medium,
                "A typed Option<&serde_json::Value> parameter is cloned before a JSON kind predicate that can reject allocated objects, arrays or strings. Rejected values can be deep-copied just to discard them.",
                "Apply the pure JSON kind predicate to the borrowed Option before cloning an accepted value. Preserve any required independent owned result. Measure accepted and rejected inputs.",
            );
        }

        if item.attrs.is_empty() {
            self.check_logic_forwarding(&item.sig, &item.block);
        }
        if matches!(&item.vis, syn::Visibility::Inherited) && item.sig.abi.is_none() {
            self.check_string_dispatch(&item.sig, &item.block);
            if item.attrs.is_empty() {
                self.check_input_independent_contract(&item.sig, &item.block);
                if direct_forwarding_function(&item.sig, &item.block) {
                    self.add(
                        item.sig.ident.span().start().line,
                        RUST_PASSTHROUGH_FUNCTION,
                        "Private Function Only Forwards Inputs",
                        Severity::Medium,
                        "A private non-generic function directly forwards every argument in order to a qualified function and returns its result unchanged.",
                        "Review whether the function owns a useful boundary, policy, naming or test seam. Inline only if the boundary adds no value; forwarding is not inherently incorrect.",
                    );
                }
            }
            if item.attrs.is_empty()
                && item.sig.asyncness.is_some()
                && item.sig.inputs.is_empty()
                && item.sig.generics.params.is_empty()
                && item.sig.generics.where_clause.is_none()
                && !matches!(&item.sig.output, ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::ImplTrait(_)))
                && constant_tail(&item.block).is_some()
            {
                self.add(
                    item.sig.ident.span().start().line,
                    RUST_CONSTANT_ASYNC_FUNCTION,
                    "Private Constant Async Function",
                    Severity::Medium,
                    "An attribute-free private async function without arguments or generic parameters returns only a literal or unit. Its body has no visible suspension or runtime work.",
                    "Review whether callers require a Future contract. If not, consider a synchronous function or direct value. Preserve deliberate future construction and API shape.",
                );
            }
            if item.attrs.is_empty() && ignored_argument_success(&item.sig, &item.block) {
                self.report_ignored_argument_success(item.sig.ident.span().start().line);
            }
        }
        if matches!(&item.vis, syn::Visibility::Inherited)
            && item.sig.abi.is_none()
            && item.sig.asyncness.is_none()
        {
            for argument in &item.sig.inputs {
                let FnArg::Typed(argument) = argument else {
                    continue;
                };
                let Some(binding) = plain_binding(&argument.pat) else {
                    continue;
                };
                if !matches!(known_type(&argument.ty), Some("String" | "Vec")) {
                    continue;
                }
                let mut uses = ReadUses::new(binding);
                uses.visit_block(&item.block);
                if uses.read && !uses.other {
                    self.add(
                        argument.span().start().line,
                        RUST_OWNED_ARGUMENT_NOT_CONSUMED,
                        "Owned Argument Used Only Through Read Views",
                        Severity::Medium,
                        "A private synchronous function takes an owned String or Vec but its visible uses are limited to read-only methods. Callers may surrender ownership or clone unnecessarily.",
                        "Review callers and prefer a borrowed parameter when ownership is not part of the contract. Preserve capacity, representation, and lifetime requirements.",
                    );
                }
            }
        }
        let outer_transaction = std::mem::replace(&mut self.transaction, TransactionEvidence {
            active: true,
            transaction: item.sig.inputs.iter().any(|argument|
                matches!(argument, FnArg::Typed(argument) if transaction_type(&argument.ty))),
            publications: Vec::new(),
        });
        visit::visit_item_fn(self, item);
        self.finish_transaction_scope(outer_transaction);
        self.loop_depth = loop_depth;
        self.async_context = async_context;
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if is_test_item(&item.attrs) {
            return;
        }
        let loop_depth = self.loop_depth;
        let async_context = self.async_context;
        self.loop_depth = 0;
        self.async_context = item.sig.asyncness.is_some();
        self.check_async_mutex(&item.sig, &item.block);
        self.check_http_length_preflight(&item.sig, &item.block);
        if let Some(line) = json_option_clone_before_shape_filter(&item.sig, &item.block) {
            self.add(
                line,
                RUST_CLONE_BEFORE_FILTER,
                "Borrowed JSON Cloned Before Shape Filter",
                Severity::Medium,
                "A typed Option<&serde_json::Value> parameter is cloned before a JSON kind predicate that can reject allocated objects, arrays or strings. Rejected values can be deep-copied just to discard them.",
                "Apply the pure JSON kind predicate to the borrowed Option before cloning an accepted value. Preserve any required independent owned result. Measure accepted and rejected inputs.",
            );
        }

        if item.attrs.is_empty() {
            self.check_logic_forwarding(&item.sig, &item.block);
        }
        if item.attrs.is_empty()
            && matches!(&item.vis, syn::Visibility::Inherited)
            && item.sig.abi.is_none()
        {
            self.check_input_independent_contract(&item.sig, &item.block);
            if operation_method_name(&item.sig.ident.to_string())
                && explicitly_ignored_inputs(&item.sig)
                && unit_result_type(&item.sig.output)
                && unit_success_tail(&item.block)
            {
                self.report_ignored_argument_success(item.sig.ident.span().start().line);
            }
        }
        let outer_transaction = std::mem::replace(&mut self.transaction, TransactionEvidence {
            active: true,
            transaction: item.sig.inputs.iter().any(|argument|
                matches!(argument, FnArg::Typed(argument) if transaction_type(&argument.ty))),
            publications: Vec::new(),
        });
        visit::visit_impl_item_fn(self, item);
        self.finish_transaction_scope(outer_transaction);
        self.loop_depth = loop_depth;
        self.async_context = async_context;
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        if !is_test_item(&item.attrs) {
            visit::visit_item_trait(self, item);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_test_item(&item.attrs) {
            return;
        }
        if let Some((path, _)) = &item.trait_
            && path_matches(path, &["Drop", "std::ops::Drop", "core::ops::Drop"])
        {
            for member in &item.items {
                let syn::ImplItem::Fn(method) = member else {
                    continue;
                };
                if method.sig.ident != "drop" || is_test_item(&method.attrs) {
                    continue;
                }
                let mut risks = DropRisks::default();
                risks.visit_block(&method.block);
                for line in risks.blocking {
                    self.add(
                        line,
                        RUST_DROP_BLOCKING,
                        "Blocking Operation in Destructor",
                        Severity::High,
                        "A destructor directly calls a qualified blocking operation. This can stall shutdown or an executor worker; the actual blocking duration is unknown.",
                        "Move fallible or blocking work into an explicit close or shutdown operation. Keep Drop a short best-effort fallback.",
                    );
                }
                for line in risks.panicking {
                    self.add(
                        line,
                        RUST_DROP_PANIC,
                        "Explicit Panic in Destructor",
                        Severity::High,
                        "A destructor contains an explicit panic or assertion macro, or a qualified panic_any call. A panic during an existing unwind can abort the process.",
                        "Return failures from explicit cleanup and keep destructor cleanup non-panicking. Preserve invariant checks through a suitable non-panicking failure path.",
                    );
                }
            }
        }
        visit::visit_item_impl(self, item);
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_alignment(&item.attrs);
        if let Some(line) = packed_repr_line(&item.attrs) {
            self.add(
                line,
                RUST_PACKED_LAYOUT_MISUSE,
                "Packed Struct Layout",
                Severity::Medium,
                "repr(packed) reduces field alignment and can make fields unaligned. Creating ordinary references to unaligned fields is undefined behavior; this is a layout audit candidate, not proof that an unsafe access exists. Packed layouts may be required by a wire format or external ABI.",
                "Use packed layout only for a documented wire-format or ABI requirement. Prefer naturally aligned in-memory types; when packed access is required, use value copies or raw-pointer unaligned operations and never create ordinary references to potentially unaligned fields.",
            );
        }
        visit::visit_item_struct(self, item);
    }

    fn visit_item_union(&mut self, item: &'ast syn::ItemUnion) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_alignment(&item.attrs);
        if let Some(line) = packed_repr_line(&item.attrs) {
            self.add(
                line,
                RUST_PACKED_LAYOUT_MISUSE,
                "Packed Union Layout",
                Severity::Medium,
                "repr(packed) reduces field alignment and can make union fields unaligned. Creating ordinary references to unaligned fields is undefined behavior; this is a layout audit candidate, not proof that an unsafe access exists. Packed layouts may be required by a wire format or external ABI.",
                "Use packed layout only for a documented wire-format or ABI requirement. Prefer naturally aligned in-memory types; when packed access is required, use value copies or raw-pointer unaligned operations and never create ordinary references to potentially unaligned fields.",
            );
        }
        visit::visit_item_union(self, item);
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if !is_test_item(&item.attrs) {
            self.check_alignment(&item.attrs);
            visit::visit_item_enum(self, item);
        }
    }

    fn visit_item_type(&mut self, item: &'ast syn::ItemType) {
        if !is_test_item(&item.attrs) {
            visit::visit_item_type(self, item);
        }
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        if !is_test_item(&item.attrs) {
            let outer = std::mem::take(&mut self.transaction);
            let loop_depth = std::mem::take(&mut self.loop_depth);
            let async_context = std::mem::take(&mut self.async_context);
            visit::visit_item_static(self, item);
            self.transaction = outer;
            self.loop_depth = loop_depth;
            self.async_context = async_context;
        }
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        if !is_test_item(&item.attrs) {
            let outer = std::mem::take(&mut self.transaction);
            let loop_depth = std::mem::take(&mut self.loop_depth);
            let async_context = std::mem::take(&mut self.async_context);
            visit::visit_item_const(self, item);
            self.transaction = outer;
            self.loop_depth = loop_depth;
            self.async_context = async_context;
        }
    }

    fn visit_field(&mut self, item: &'ast syn::Field) {
        if !is_test_item(&item.attrs) {
            visit::visit_field(self, item);
        }
    }

    fn visit_variant(&mut self, item: &'ast syn::Variant) {
        if !is_test_item(&item.attrs) {
            visit::visit_variant(self, item);
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.check_logic_block(block);
        for (index, statement) in block.stmts.iter().enumerate() {
            if let Some(line) = json_copy::adjacent_selected_decode(block, index) {
                self.report_selected_json_clone(line);
            }
            if let Some((line, encoding)) = json_size::guarded_length(block, index) {
                self.add(
                    line,
                    RUST_INTERMEDIATE_COLLECT,
                    "JSON Buffer Retained Only for a Size Guard",
                    Severity::Medium,
                    match encoding {
                        json_size::Encoding::Vec => "A named serde_json::to_vec buffer is checked by an adjacent returning size guard, and its bounded visible remaining scope uses it only through len(). The encoded bytes themselves are not consumed.",
                        json_size::Encoding::String => "A named serde_json::to_string buffer is checked by an adjacent returning size guard, and its bounded visible remaining scope uses it only through len(). The encoded text itself is not consumed.",
                    },
                    "Review counting or limit-aware serialization through a writer instead of materializing the full document. Preserve serialization errors, the exact byte rule, and other validation behavior.",
                );
            }
            if let Some(line) = stream_limits::metadata_only_full_read(block, index) {
                self.report_metadata_full_read(line);
            }
            if let Some(line) = growing_vec_dedup(block, index) {
                self.add(
                    line,
                    RUST_SLICE_MEMBERSHIP_IN_LOOP,
                    "Growing Vec Membership Before Ordered Deduplication",
                    Severity::Medium,
                    "A fresh Vec grows whenever a linear membership search misses. With distinct elements this can compare every pair; maintaining a separate cloned membership Vec also duplicates accepted values.",
                    "Review input cardinality and an order-preserving indexed dedup strategy if appropriate. Preserve equality, first occurrence order, memory use and any generic type or Clone constraints; keep small bounded cases simple.",
                );
            }
            if self.async_context
                && matches!(statement, syn::Stmt::Expr(Expr::Loop(_), _))
                && let Some(line) = stream_limits::metadata_only_buffering(block, index)
            {
                self.add(
                        line,
                        RUST_FULL_STREAM_BUFFER,
                        "File Size Preflight Before Unbounded Stream Accumulation",
                        Severity::Medium,
                        "A metadata length check precedes buffering a file until EOF; the visible repeated body accumulates each chunk without checking the running byte count. Metadata alone does not bound subsequent reads.",
                        "Review the byte budget while reading, and preserve digest verification, EOF and error semantics. Retain full reads when an independent enforceable bound is established.",
                    );
            }
        }
        for pair in block.stmts.windows(2) {
            if pair.iter().any(conditional_statement) {
                continue;
            }
            if self.async_context
                && let (
                    Some((first_binding, first_url, _)),
                    Some((second_binding, second_url, line)),
                ) = (literal_get_binding(&pair[0]), literal_get_binding(&pair[1]))
                && first_binding != second_binding
                && first_url != second_url
            {
                self.add(
                    line,
                    RUST_SEQUENTIAL_HTTP_GET,
                    "Adjacent HTTP GET Requests Awaited Sequentially",
                    Severity::Medium,
                    "Two adjacent local bindings await qualified reqwest::get calls with different literal URLs. No argument dependency is visible; remote ordering and failure semantics are unknown.",
                    "Review whether the operations are independent and can share a reusable client and bounded concurrent execution. Preserve fail-fast behavior, cancellation, request ordering and rate limits when required.",
                );
            }
            if let Some(line) = split_vec_before_fixed_arity(pair) {
                self.add(
                    line,
                    RUST_INTERMEDIATE_COLLECT,
                    "Split Materialized Before a Fixed Part Count Check",
                    Severity::Medium,
                    "A direct delimiter split is collected into a Vec before testing for a small fixed number of parts. Inputs with extra delimiters are fully materialized before the count check.",
                    "Review a bounded split that reads only through the largest accepted part count plus one. Preserve empty segments, the original delimiter and accepted counts, and keep the Vec if other consumers require the full collection.",
                );
            }
            if let Some(line) = repeated_zero_fill(pair) {
                self.add(
                    line,
                    RUST_REDUNDANT_ZERO_FILL,
                    "Immediate Repeated Byte Buffer Initialization",
                    Severity::Medium,
                    "A mutable local byte array initialized to zero is immediately filled with zero again, with no intervening operation.",
                    "Keep one safe initialization. The optimizer may already eliminate the redundant store; do not introduce uninitialized storage merely to avoid zeroing.",
                );
            }
            if let (Some(first), Some(second)) =
                (sort_statement(&pair[0]), sort_statement(&pair[1]))
                && first.method == second.method
                && local_path_name(&first.receiver).is_some()
                && local_path_name(&first.receiver) == local_path_name(&second.receiver)
            {
                self.add(
                    second.span().start().line,
                    RUST_REPEATED_SORT,
                    "Consecutive Sorts of Same Receiver",
                    Severity::Medium,
                    "Two adjacent statements invoke the same argument-free sort on the same local receiver, with no intervening operation visible.",
                    "Review whether the second sort is needed. Receiver types, comparison side effects and unstable ordering of equal elements are not resolved.",
                );
            }
            if let Some((line, count)) = known_vec_growth(pair) {
                self.add(
                    line,
                    RUST_UNPLANNED_COLLECTION_GROWTH,
                    "Vec Growth With Known Element Count",
                    Severity::Medium,
                    format!("A new Vec is immediately filled by a literal range loop with one direct push per iteration ({count} elements). The count is available before allocation."),
                    "Consider Vec::with_capacity or collecting the range directly when this preserves allocation timing and resource limits. Do not reserve untrusted or excessive sizes.",
                );
            }
        }
        if let Some(line) = sort_for_extremum(block) {
            self.add(
                line,
                RUST_SORT_FOR_EXTREMUM,
                "Local Vec Sorted Only for Endpoint Consumption",
                Severity::Medium,
                "A newly bound local Vec is sorted and immediately consumed through into_iter().next() or next_back() as the block result.",
                "Consider min or max on the original iterator when equivalent. Preserve equal-key selection, comparison side effects, eager ordering and drop timing.",
            );
        }
        // Bound repeated suffix walks. An incomplete scan cannot establish
        // that every visible use is read-only, so omit that candidate instead
        // of reporting from a prefix. This is a deliberate coverage trade-off.
        const MAX_READ_USE_STATEMENTS: usize = 64;
        for (index, statement) in block.stmts.iter().enumerate() {
            let syn::Stmt::Local(local) = statement else {
                continue;
            };
            if conditional_statement(statement) || is_test_item(&local.attrs) {
                continue;
            }
            let remaining = &block.stmts[index + 1..];
            if remaining.len() > MAX_READ_USE_STATEMENTS {
                continue;
            }
            let Some(binding) = plain_binding(&local.pat) else {
                continue;
            };
            let Some(init) = &local.init else { continue };
            if init.diverge.is_some() {
                continue;
            }
            let Some(owner) = reference_counted_new(&init.expr) else {
                continue;
            };
            let mut uses = ReadUses::new(binding);
            for next in remaining {
                if conditional_statement(next) {
                    uses.other = true;
                    break;
                }
                uses.visit_stmt(next);
                if uses.other {
                    break;
                }
            }
            if uses.read && !uses.other {
                self.report_reference_counting(init.expr.span().start().line, owner);
            }
        }
        visit::visit_block(self, block);
    }

    fn visit_stmt(&mut self, statement: &'ast syn::Stmt) {
        if is_test_item(statement_attributes(statement)) {
            return;
        }
        self.check_logic_statement(statement);
        let discarded = match statement {
            syn::Stmt::Expr(expression, Some(_)) => Some(expression),
            syn::Stmt::Local(local)
                if local.attrs.is_empty() && matches!(&local.pat, syn::Pat::Wild(_)) =>
            {
                local.init.as_ref().map(|init| init.expr.as_ref())
            }
            _ => None,
        };
        if let Some(expression) = discarded
            && let Expr::Call(call) = strip_parens(expression)
            && call.attrs.is_empty()
            && raw_owner_call(call, "into_raw").is_some()
        {
            self.add(
                call.span().start().line,
                RUST_DISCARDED_RAW_OWNER,
                "Raw Owning Pointer Discarded",
                Severity::High,
                "A conventional Box/Rc/Arc into_raw result is discarded without retaining the returned pointer. The transferred ownership or strong reference is not reclaimed by this expression.",
                "Keep the original owner or retain and transfer the raw pointer under an explicit ownership contract. Recover exactly the ownership that was transferred, with the matching allocator and API; do not fabricate a pointer or reclaim it twice.",
            );
        }
        visit::visit_stmt(self, statement);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if is_test_item(&local.attrs) {
            return;
        }
        self.check_lookup_absence_local(local);
        if self.loop_depth > 0
            && let Some(init) = &local.init
            && let Some(owner) = fresh_buffer(&init.expr)
        {
            self.add(
                init.expr.span().start().line,
                RUST_REUSE_HOT_ALLOCATIONS,
                "Fresh Buffer With Capacity Inside Loop",
                Severity::Medium,
                format!("A fresh {owner} with explicit positive capacity is constructed in a repeatedly evaluated region. This may repeatedly allocate storage rather than reuse it."),
                "Review whether the buffer is iteration-local scratch storage and can be cleared and reused. Keep independent buffers when ownership escapes or retained capacity would be excessive.",
            );
        }
        let typed_size = match &local.pat {
            syn::Pat::Type(typed) => fixed_array_size(&typed.ty),
            _ => None,
        };
        let size = typed_size.or_else(|| {
            let init = local.init.as_ref()?;
            let Expr::Repeat(repeat) = strip_parens(&init.expr) else {
                return None;
            };
            let Expr::Lit(value) = strip_parens(&repeat.expr) else {
                return None;
            };
            let width = match &value.lit {
                Lit::Int(number) => primitive_width(number.suffix()),
                Lit::Float(number) => primitive_width(number.suffix()),
                Lit::Bool(_) | Lit::Byte(_) => Some(1),
                Lit::Char(_) => Some(4),
                _ => None,
            }?;
            width.checked_mul(literal_length(&repeat.len)?)
        });
        if let Some(bytes) = size.filter(|bytes| *bytes >= 64 * 1024) {
            self.add(
                local.span().start().line,
                RUST_LARGE_STACK_ALLOCATION,
                "Large Local Fixed-Size Array",
                Severity::Medium,
                format!("A local array has {bytes} bytes of syntactically known primitive element storage. Actual stack placement, optimization, and async future layout are not known."),
                "Review the thread stack or future size budget. Consider a heap-backed buffer constructed without a large stack temporary, chunking, or caller-owned scratch storage when appropriate.",
            );
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_for_loop(&mut self, item: &'ast ExprForLoop) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_for(item);
        for attribute in &item.attrs {
            self.visit_attribute(attribute);
        }
        self.visit_pat(&item.pat);
        for line in linear_lookup::for_loop(item).into_iter().flatten() {
            self.add(
                line,
                RUST_REPEATED_LINEAR_LOOKUP,
                "Repeated Linear Key Lookup in a For Loop",
                Severity::Medium,
                "A leading loop statement searches a captured collection from its beginning, comparing keys rooted in the current outer and inner items. Standard slice or Vec iterators can require a pass per outer item; zero-argument key accessors are not proven pure.",
                "Measure the actual collection sizes and review a reusable index where the keys and collection remain stable. Preserve first-match semantics, missing-key behavior, key accessor effects, and iteration order.",
            );
        }
        if let Some(line) = linear_dedup_loop(item) {
            self.add(
                line,
                RUST_LINEAR_DEDUP_LOOP,
                "Linear Membership Before Each Deduplication Push",
                Severity::Medium,
                "A for loop checks whether its accumulating output contains the current item before pushing it. If the output is a Vec or another linear sequence, this can require quadratic work.",
                "For large inputs, consider a separate set of seen keys while preserving output order, equality semantics and memory limits. Keep linear scans when small input sizes justify them.",
            );
        }
        if reversed_literal_range(&item.expr) {
            self.add(
                item.expr.span().start().line,
                RUST_REVERSED_LITERAL_RANGE,
                "Descending Endpoints in Forward Range",
                Severity::Medium,
                "A for loop directly iterates a literal numeric range whose start exceeds its end. An ordinary forward integer range produces no elements.",
                "Review the intended bounds. For descending iteration, construct the appropriate ascending range and reverse it; preserve endpoint inclusion and intentional empty ranges.",
            );
        }
        // The iterable expression is evaluated once per entry to this loop.
        self.visit_expr(&item.expr);
        self.loop_depth += 1;
        self.visit_block(&item.body);
        self.loop_depth -= 1;
    }

    fn visit_expr_closure(&mut self, item: &'ast syn::ExprClosure) {
        if is_test_item(&item.attrs) {
            return;
        }
        let loop_depth = self.loop_depth;
        let async_context = self.async_context;
        self.loop_depth = 0;
        self.async_context = item.asyncness.is_some();
        let outer_transaction = std::mem::replace(
            &mut self.transaction,
            TransactionEvidence {
                active: true,
                transaction: false,
                publications: Vec::new(),
            },
        );
        visit::visit_expr_closure(self, item);
        self.finish_transaction_scope(outer_transaction);
        self.loop_depth = loop_depth;
        self.async_context = async_context;
    }

    fn visit_expr_async(&mut self, item: &'ast syn::ExprAsync) {
        if is_test_item(&item.attrs) {
            return;
        }
        let loop_depth = self.loop_depth;
        let async_context = self.async_context;
        self.loop_depth = 0;
        self.async_context = true;
        let outer_transaction = std::mem::replace(
            &mut self.transaction,
            TransactionEvidence {
                active: true,
                transaction: false,
                publications: Vec::new(),
            },
        );
        visit::visit_expr_async(self, item);
        self.finish_transaction_scope(outer_transaction);
        self.loop_depth = loop_depth;
        self.async_context = async_context;
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if is_test_item(&item.attrs) {
            return;
        }
        let loop_depth = self.loop_depth;
        let async_context = self.async_context;
        self.loop_depth = 0;
        self.async_context = item.sig.asyncness.is_some();
        if let Some(block) = &item.default {
            self.check_async_mutex(&item.sig, block);
            self.check_http_length_preflight(&item.sig, block);
        }
        let outer_transaction = std::mem::replace(&mut self.transaction, TransactionEvidence {
            active: true,
            transaction: item.sig.inputs.iter().any(|argument|
                matches!(argument, FnArg::Typed(argument) if transaction_type(&argument.ty))),
            publications: Vec::new(),
        });
        visit::visit_trait_item_fn(self, item);
        self.finish_transaction_scope(outer_transaction);
        self.loop_depth = loop_depth;
        self.async_context = async_context;
    }

    fn visit_expr_while(&mut self, item: &'ast ExprWhile) {
        if is_test_item(&item.attrs) {
            return;
        }
        if self.async_context && spin_only_block(&item.body) {
            let mut suspension = PossibleSuspension::default();
            suspension.visit_expr(&item.cond);
            if !suspension.found {
                self.report_async_spin(item.span().start().line);
            }
        }
        self.loop_depth += 1;
        visit::visit_expr_while(self, item);
        self.loop_depth -= 1;
    }

    fn visit_expr_loop(&mut self, item: &'ast ExprLoop) {
        if is_test_item(&item.attrs) {
            return;
        }
        if self.async_context && spin_only_block(&item.body) {
            self.report_async_spin(item.span().start().line);
        }
        if let Some(line) = retry_without_visible_bound(item) {
            self.add(
                line,
                RUST_RETRY_WITHOUT_BOUND,
                "Immediate Retry Loop Without Visible Limit",
                Severity::Medium,
                "A loop retries on every Err and exits only on Ok, with no explicit limit, delay, or error classification in the loop body. The operation itself may impose a bound or wait.",
                "Review the operation's retry contract. For transient failures use a suitable attempt or time budget, cancellation, backoff and error classification. Preserve explicit perpetual supervision where intended.",
            );
        }
        self.loop_depth += 1;
        visit::visit_expr_loop(self, item);
        self.loop_depth -= 1;
    }

    fn visit_generics(&mut self, item: &'ast syn::Generics) {
        let mut bounds = BTreeSet::new();
        let mut duplicates = Vec::new();
        // Where predicates may name non-parameter types. Index the exact
        // declared type names once rather than rescan every parameter for
        // every predicate. Bound collection/report order stays unchanged.
        let mut type_parameters = BTreeSet::new();
        for parameter in &item.params {
            if let GenericParam::Type(parameter) = parameter {
                let name = parameter.ident.to_string();
                collect_duplicate_bounds(&name, &parameter.bounds, &mut bounds, &mut duplicates);
                if item.where_clause.is_some() {
                    type_parameters.insert(name);
                }
            }
        }
        if let Some(clause) = &item.where_clause {
            for predicate in &clause.predicates {
                let WherePredicate::Type(predicate) = predicate else {
                    continue;
                };
                if predicate.lifetimes.is_some() {
                    continue;
                }
                let Type::Path(path) = &predicate.bounded_ty else {
                    continue;
                };
                if path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || path.path.segments.len() != 1
                    || !matches!(&path.path.segments[0].arguments, PathArguments::None)
                {
                    continue;
                }
                let name = path.path.segments[0].ident.to_string();
                if type_parameters.contains(name.as_str()) {
                    collect_duplicate_bounds(
                        &name,
                        &predicate.bounds,
                        &mut bounds,
                        &mut duplicates,
                    );
                }
            }
        }
        for (line, parameter, bound) in duplicates {
            self.add(
                line,
                RUST_OVERGENERALIZED_GENERICS,
                "Repeated Generic Constraint",
                Severity::Medium,
                format!("Type parameter {parameter} repeats the same simple bound {bound} in its declaration or where clause."),
                "Keep the constraint once in the appropriate declaration or where clause. Do not remove distinct bounds without checking their contracts.",
            );
        }
        visit::visit_generics(self, item);
    }

    fn visit_signature(&mut self, item: &'ast Signature) {
        self.check_zero_copy_deserialization(item);
        visit::visit_signature(self, item);
    }

    fn visit_expr_reference(&mut self, item: &'ast syn::ExprReference) {
        if let Expr::MethodCall(call) = strip_parens(&item.expr) {
            self.check_borrowed_conversion(call);
        }
        visit::visit_expr_reference(self, item);
    }

    fn visit_expr_method_call(&mut self, item: &'ast ExprMethodCall) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_method(item);
        let method = item.method.to_string();
        if let Some((line, encoding)) = json_size::direct_length(item) {
            self.add(
                line,
                RUST_INTERMEDIATE_COLLECT,
                "JSON Buffer Materialized Only to Count Encoded Bytes",
                Severity::Medium,
                match encoding {
                    json_size::Encoding::Vec => "A qualified serde_json::to_vec result is consumed only to obtain its byte length. This allocates the entire encoded document even though the bytes themselves are not used.",
                    json_size::Encoding::String => "A qualified serde_json::to_string result is consumed only to obtain its byte length. This allocates the entire encoded text even though its contents are not used.",
                },
                "Review using serde_json::to_writer with a checked counting writer, or an explicitly bounded writer when only a size ceiling matters. Preserve encoding, serialization errors and the caller's size or fallback contract.",
            );
        }
        if ((method == "push" && item.args.len() == 1)
            || (method == "insert" && item.args.len() == 2))
            && let Some(entry) = item.args.last()
        {
            // Only a direct entry (including a flat key/value tuple). Do not
            // infer ownership or inspect arbitrary nested calls and closures.
            let mut report = |entry: &Expr| {
                if let Some(line) = empty_serialized_entry(entry) {
                    self.add(
                        line,
                        ANTI_SWALLOW,
                        "Serialization Failure Replaced by Empty Collection Entry",
                        Severity::High,
                        "A qualified serde_json::to_value result is replaced by null or an empty array and immediately inserted into a collection. An encoding failure is indistinguishable from a real empty entry at this boundary.",
                        "Review the error contract. Propagate the serialization failure or record an explicit diagnostic before intentionally keeping an empty entry; do not infer that serialization can fail for this concrete type.",
                    );
                }
            };
            if let Expr::Tuple(tuple) = strip_parens(entry) {
                if tuple.elems.len() <= 4 {
                    for element in &tuple.elems {
                        report(element);
                    }
                }
            } else {
                report(entry);
            }
        }
        if self.transaction.active && item.attrs.is_empty() && item.turbofish.is_none() {
            if (method == "begin" && item.args.is_empty())
                || (method == "begin_with_config" && item.args.len() == 2)
            {
                self.transaction.transaction = true;
            }
            if method == "publish" && publication_receiver(&item.receiver) {
                self.transaction.publications.push(item.span().start().line);
            }
        }
        if self.loop_depth > 0 && slice_membership(item) {
            self.add(
                item.span().start().line,
                RUST_SLICE_MEMBERSHIP_IN_LOOP,
                "Slice Membership Search in Loop",
                Severity::Medium,
                "A repeated region calls as_slice().contains(...). On an ordinary slice, each membership check can scan the sequence.",
                "Review the collection size and query count. Consider a reusable membership index only when it preserves equality semantics, freshness and memory bounds.",
            );
        }
        if method == "filter"
            && item.args.len() == 1
            && item.turbofish.is_none()
            && direct_iter(&item.receiver)
            && item.args.first().is_some_and(slice_filter_predicate)
        {
            self.add(
                item.span().start().line,
                RUST_LINEAR_MEMBERSHIP_FILTER,
                "Iterator Filter Searches Another Slice",
                Severity::Medium,
                "An iter().filter closure directly tests its element against another as_slice().contains(...) expression. Ordinary slice membership can scan the second sequence for each examined item.",
                "Consider a membership index for sufficiently large inputs when ordering, duplicates, equality and index lifetime remain correct. Do not assume hashing is faster for small slices.",
            );
        }
        if matches!(
            method.as_str(),
            "find" | "find_map" | "position" | "any" | "all"
        ) && item.args.len() == 1
            && item.turbofish.is_none()
            && cloned_into_iter(&item.receiver)
        {
            self.add(
                item.span().start().line,
                RUST_CLONE_BEFORE_SEARCH,
                "Owned Clone Before Iterator Search",
                Severity::Medium,
                "A clone().into_iter() chain is immediately searched or tested. For an owning collection, this may clone all elements even when the consumer stops early.",
                "Review whether searching by reference and cloning only the selected value preserves ownership, predicate behavior and drop timing. Keep an independent snapshot if required.",
            );
        }
        if method == "filter"
            && let Some(line) = linear_lookup::filter_membership(item)
        {
            self.add(
                line,
                RUST_REPEATED_LINEAR_LOOKUP,
                "Repeated Linear Key Membership in an Iterator Filter",
                Severity::Medium,
                "An iterator filter searches the same captured collection with any() for each outer item, comparing their keys. Standard slice or Vec iterators can require a scan per item.",
                "Measure the input sizes. Review a reusable membership index where equality and key freshness permit; preserve outer order, duplicates, predicate effects and rejection semantics.",
            );
        }
        if method == "map"
            && let Some(line) = linear_lookup::mapping_optional_position(item)
        {
            self.add(
                line,
                RUST_REPEATED_LINEAR_LOOKUP,
                "Repeated Linear Position for an Optional Mapped Key",
                Severity::Medium,
                "A mapping closure resolves an optional field by scanning the same captured collection for each present key. Repeated standard Vec/slice position searches can multiply the input sizes.",
                "Review a reusable key-to-first-position index for large inputs. Preserve absent/missing keys, first-match ordering for duplicates and the outer output order.",
            );
        }
        if matches!(method.as_str(), "map" | "filter_map")
            && let Some(line) = linear_lookup::mapping(item)
        {
            self.add(
                line,
                RUST_REPEATED_LINEAR_LOOKUP,
                "Repeated Linear Key Lookup in an Iterator Mapping",
                Severity::Medium,
                "A mapping closure searches a captured collection from its beginning for each item it maps, comparing the inner and outer keys. A standard slice or Vec can require one full pass per item.",
                "Measure both collections. A reusable index can help for large inputs, but preserve the first matching value when keys repeat, missing-key behavior, and the outer iteration order.",
            );
        }
        if matches!(method.as_str(), "is_ok" | "is_err")
            && let Some(line) = json_clone_for_status(item)
        {
            self.add(
                line,
                RUST_JSON_CLONE_FOR_STATUS,
                "JSON Cloned for a Deserialization Status Check",
                Severity::Medium,
                "A local JSON value or field is cloned into serde_json::from_value, and only the Result status is used. Cloning a JSON object or array copies its contents before deserialization begins.",
                "Measure with representative valid and invalid payloads. Review borrowed deserialization only if it preserves acceptance and rejection, including custom visitors. An owned deserializer can reuse allocations, so borrowing is not always cheaper.",
            );
        }
        if method == "filter"
            && let Some(line) = repeated_filter_normalization(item)
        {
            self.add(
                line,
                RUST_REPEATED_FILTER_NORMALIZATION,
                "Captured Text Normalized for Each Filter Item",
                Severity::Medium,
                "A direct iter().filter closure trims and lowercases an optional captured value for every item it tests. Standard string lowercasing builds an owned string even though the input is not the current item.",
                "When the captured value is stable and these are standard string methods, consider normalizing it once per filter pass. Preserve Unicode versus ASCII handling, None and empty strings, and lazy evaluation when an empty iterator should do no work.",
            );
        }
        if method == "replace"
            && let Some((start, distinct)) = literal_string_replacement_run(item)
            && self.replacement_runs.insert((start.line, start.column))
            && distinct
        {
            self.add(
                start.line,
                RUST_LITERAL_REPLACE_CHAIN,
                "Repeated Whole-String Literal Replacements",
                Severity::Medium,
                "Several consecutive standard str::replace calls with distinct literals each build a fresh String, even on nonempty inputs with no matching patterns.",
                "Measure this cost on representative input before changing the implementation. Preserve replacement order and cascading behavior; distinct literals do not establish that the replacements can be combined.",
            );
        }
        if matches!(method.as_str(), "sort_by_key" | "sort_unstable_by_key")
            && item.args.len() == 1
            && item.turbofish.is_none()
            && let Some(conversion) = item.args.first().and_then(string_sort_key)
        {
            self.add(
                item.span().start().line,
                RUST_ALLOCATING_SORT_KEY,
                "String Conversion Repeated by Sort Key",
                Severity::Medium,
                match conversion {
                    SortKeyConversion::Item => "A sorting key closure directly converts its item to a String. Ordinary sort_by_key may evaluate the key repeatedly during sorting.",
                    SortKeyConversion::FieldOrTuple => "A sorting key closure constructs an owned String from an item field or a flat tuple component. Ordinary sorting may evaluate that conversion many times per item.",
                },
                "Review whether an equivalent borrowed key or cached/precomputed key is suitable. Preserve ordering, side effects, stability and memory requirements; do not substitute a stable sort for an unstable sort blindly.",
            );
        }
        if matches!(method.as_str(), "read_to_end" | "read_to_string")
            && item.args.len() == 1
            && item.turbofish.is_none()
            && (direct_sync_reader(&item.receiver) || direct_async_reader(&item.receiver))
        {
            self.report_full_stream_buffer(item.span().start().line);
        }
        if method == "bytes"
            && item.args.is_empty()
            && item.turbofish.is_none()
            && direct_file_open(&item.receiver)
        {
            self.add(
                item.span().start().line,
                RUST_UNBUFFERED_FILE_BYTES,
                "Byte Iterator Directly Over File",
                Severity::Medium,
                "A standard File is immediately consumed by bytes without visible buffering. Individual byte reads can cause excessive system calls.",
                "Use BufReader or a chunked read loop while preserving streaming and error semantics. Keep byte-level reading when its cost is justified.",
            );
        }
        if matches!(method.as_str(), "bytes" | "text" | "json")
            && item.args.is_empty()
            && (method == "json" || item.turbofish.is_none())
            && direct_reqwest_response(&item.receiver)
        {
            self.add(
                item.span().start().line,
                RUST_HTTP_FULL_BODY_BUFFER,
                "HTTP Response Materialized Without Visible Size Limit",
                Severity::Medium,
                "A directly awaited reqwest::get response is immediately consumed by bytes, text or json. No response-body size limit is visible in this expression.",
                "For potentially large or untrusted bodies, enforce a byte budget while streaming, or use a separately proven response limit. Preserve normal bounded-response handling where appropriate.",
            );
        }
        self.check_boolean_arguments(&item.args);
        if item.attrs.is_empty()
            && item.args.len() == 1
            && item.turbofish.is_none()
            && let Some((primitive, policy)) = overflowing_literal_policy(item)
        {
            self.add(
                item.span().start().line,
                RUST_LITERAL_OVERFLOW_POLICY,
                "Literal Arithmetic Invokes Overflow Policy",
                Severity::Medium,
                format!("Explicit {primitive} literal operands exceed the type range for this {policy} operation. The overflow behavior is exercised, not merely a defensive fallback."),
                "Verify that wraparound or clamping is intentional. Use checked arithmetic and a typed error when overflow violates the numeric or domain contract.",
            );
        }
        if item.args.is_empty()
            && item.turbofish.is_none()
            && matches!(
                method.as_str(),
                "assume_init"
                    | "assume_init_read"
                    | "assume_init_ref"
                    | "assume_init_mut"
                    | "assume_init_drop"
            )
            && fresh_uninitialized(&item.receiver)
        {
            self.report_immediate_assume_init(item.span().start().line);
        }
        if item.attrs.is_empty()
            && item.turbofish.is_none()
            && ((method == "map_err" && item.args.len() == 1)
                || (method == "ok" && item.args.is_empty()))
            && let Some(line) = json_clone_decode(&item.receiver)
        {
            self.add(
                line,
                RUST_ZERO_COPY_OPPORTUNITY,
                "JSON Cloned Before Owned Deserialization",
                Severity::Medium,
                "A local JSON value or field is cloned into serde_json::from_value before the Result is mapped to an error or Option. A deep clone can duplicate even fields that the returned type never reads.",
                "Move the original value if it is no longer needed, or review deserialization from a borrowed Value when the input must remain available. Compare the accepted output and rejection behavior, including custom Serde visitors. Owned deserialization can reuse allocations, so measure rather than assuming a universal improvement.",
            );
        }
        if item.attrs.is_empty()
            && item.turbofish.is_none()
            && ((method == "map_err" && item.args.len() == 1)
                || (method == "ok" && item.args.is_empty()))
            && let Some(line) = json_copy::selected_clone_decode(&item.receiver)
        {
            self.report_selected_json_clone(line);
        }
        if let Some((line, projection)) = json_copy::cloned_array_projection(item) {
            self.add(
                line,
                RUST_INTERMEDIATE_COLLECT,
                "Entire JSON Array Cloned Before Collected Projection",
                Severity::Medium,
                match projection {
                    json_copy::ArrayProjection::Text => "An entire JSON array is cloned before filtering it into owned strings. Even discarded non-string values are recursively copied.",
                    json_copy::ArrayProjection::Decode => "An entire borrowed JSON array is cloned before a collected per-item serde_json::from_value projection, duplicating even fields skipped by the decoded types.",
                },
                "Review iterating borrowed elements or consuming an already-owned JSON array directly. Preserve missing/non-array handling, order, rejected-entry handling and decoded output/error semantics; do not assume borrowed deserialization always wins.",
            );
        }
        if let Some(reason) = redundant_whitespace_adapter(item) {
            self.add(
                item.method.span().start().line,
                RUST_REDUNDANT_WHITESPACE_ADAPTER,
                "Redundant Adapter After Whitespace Split",
                Severity::Medium,
                reason,
                "When the receiver is the standard str iterator, remove this adapter and retain the same split method. Do not remove trimming or empty checks after arbitrary delimiter splits or token transformations.",
            );
        }
        if matches!(method.as_str(), "chain" | "zip")
            && item.args.len() == 1
            && item.turbofish.is_none()
            && let Some(Expr::MethodCall(collected)) = item.args.first().map(strip_parens)
            && is_explicit_vec_collect(collected)
        {
            self.report_intermediate_collect(collected.span().start().line);
        }
        if self.async_context
            && matches!(method.as_str(), "status" | "output" | "spawn")
            && item.args.is_empty()
            && item.turbofish.is_none()
            && direct_std_command(&item.receiver)
        {
            self.add(item.span().start().line, BLOCKING_IO_IN_ASYNC, "Blocking Process Execution in Async Code",
                Severity::High,
                "A synchronous std::process::Command operation appears directly in an async body. Process execution or creation can block an executor worker.",
                "Use tokio::process::Command or execute inside tokio::task::spawn_blocking.");
        }
        if method == "abort"
            && item.args.is_empty()
            && item.turbofish.is_none()
            && is_blocking_spawn(&item.receiver)
        {
            self.report_blocking_task_cancellation(item.span().start().line);
        }
        if let Some(line) = discarded_directory_entries(item) {
            self.add(
                line,
                RUST_IO_ERROR_DISCARDED,
                "Directory Iteration Errors Filtered Out",
                Severity::Medium,
                "A qualified std::fs::read_dir iterator passes entries through filter_map(Result::ok). A successful directory open does not guarantee every entry can be read; per-entry errors are silently removed from the resulting inventory.",
                "Review whether the caller requires a complete inventory. Propagate per-entry errors or explicitly record expected best-effort skips; preserve ordering and downstream selection semantics.",
            );
        }
        if method == "ok"
            && item.args.is_empty()
            && item.turbofish.is_none()
            && qualified_fallible_io(&item.receiver)
        {
            self.add(
                item.span().start().line,
                RUST_IO_ERROR_DISCARDED,
                "I/O Error Converted Directly to Option",
                Severity::Medium,
                "A qualified standard filesystem operation is immediately converted to Option with ok(). Distinct I/O failures become indistinguishable from absence.",
                "Preserve the Result or handle the expected error kind explicitly, propagating other failures. Keep intentional best-effort reads only under an explicit owner contract.",
            );
        }
        if method == "unwrap_or_else"
            && item.args.len() == 1
            && item.args.first().is_some_and(direct_poison_extractor)
            && single_argument_call(
                &item.receiver,
                &[
                    "std::sync::Mutex::lock",
                    "std::sync::RwLock::read",
                    "std::sync::RwLock::write",
                ],
            )
        {
            self.add(
                item.span().start().line,
                RUST_POISON_RECOVERY,
                "Poisoned Lock Recovered Without Local Validation",
                Severity::Medium,
                "A qualified standard lock acquisition directly recovers through PoisonError::into_inner without visible validation in the recovery expression. The caller may validate the value later.",
                "Review the protected invariant and fail closed, rebuild, or validate and repair the state before normal use. Recover directly only when the invariant cannot be compromised.",
            );
        }
        if item.args.is_empty() && item.turbofish.is_none() {
            if method == "into_owned"
                && single_argument_call(
                    &item.receiver,
                    &[
                        "Cow::Owned",
                        "std::borrow::Cow::Owned",
                        "alloc::borrow::Cow::Owned",
                    ],
                )
            {
                self.add(
                    item.span().start().line,
                    RUST_REDUNDANT_COW,
                    "Owned Cow Immediately Unwrapped",
                    Severity::Medium,
                    "An explicitly owned Cow variant is immediately converted back to its owned value. No borrowed variant or clone-on-write behavior is used in between.",
                    "Consider using the original owned value directly, preserving any type annotation or inference constraint supplied by the wrapper.",
                );
            }
            if method == "into_inner"
                && single_argument_call(
                    &item.receiver,
                    &[
                        "RefCell::new",
                        "std::cell::RefCell::new",
                        "core::cell::RefCell::new",
                    ],
                )
            {
                self.report_redundant_refcell(item.span().start().line);
            }
        }
        if method == "map_err"
            && item.args.len() == 1
            && item.args.first().is_some_and(stringifying_error)
        {
            self.add(
                item.span().start().line,
                RUST_ERROR_TYPE_ERASURE,
                "Error Mapped Directly to String",
                Severity::Medium,
                "map_err converts its error directly to text. For a Result this discards the structured error value and its source chain; the owning boundary is not resolved.",
                "Preserve the typed error or attach context with an error type that retains the source. Convert to text at a deliberate presentation or protocol boundary.",
            );
        }
        if self.async_context
            && scalar_inspection(item)
            && let Expr::Await(awaited) = strip_parens(&item.receiver)
            && let Expr::Call(lock) = strip_parens(&awaited.base)
            && matches!(lock.func.as_ref(), Expr::Path(function) if function.qself.is_none()
                && path_matches(&function.path, &["tokio::sync::Mutex::lock"]))
            && lock.args.len() == 1
        {
            self.report_short_async_lock(item.span().start().line);
        }
        if self.loop_depth > 0
            && method == "push"
            && item.args.len() == 1
            && matches!(item.args.first().map(strip_parens), Some(Expr::Call(call)) if is_tokio_spawn(call))
        {
            self.add(
                item.span().start().line,
                RUST_UNBOUNDED_TASK_FANOUT,
                "Spawned Task Handle Accumulated Inside Loop",
                Severity::Medium,
                "A loop pushes a new Tokio JoinHandle into a collection. The syntax does not establish a bound on concurrent tasks or prove that admission is missing.",
                "Verify a bounded input, semaphore, bounded task set, or other admission policy before launching tasks. Retaining handles alone does not limit concurrency.",
            );
        }
        if item.args.is_empty()
            && is_read_only_borrow_method(&method)
            && let Some(owner) = reference_counted_new(&item.receiver)
        {
            self.report_reference_counting(item.receiver.span().start().line, owner);
        }
        if let Expr::MethodCall(inner) = strip_parens(&item.receiver) {
            if item.args.is_empty()
                && item.turbofish.is_none()
                && is_read_only_borrow_method(&method)
            {
                self.check_borrowed_conversion(inner);
            }
            if item.args.is_empty()
                && item.turbofish.is_none()
                && matches!(method.as_str(), "into_iter" | "len" | "is_empty")
                && is_explicit_vec_collect(inner)
                // Leave the verified literal split/count overlap to
                // Clippy's opt-in needless_collect. Other consumers are unchanged.
                && !(method == "len" && is_literal_delimiter_split(&inner.receiver))
            {
                self.report_intermediate_collect(inner.span().start().line);
            }
            if joins_temporary_whitespace_tokens(item, inner) {
                self.add(
                    inner.method.span().start().line,
                    RUST_INTERMEDIATE_COLLECT,
                    "Temporary Vec Used Only to Normalize Whitespace",
                    Severity::Medium,
                    "Whitespace-delimited string slices are collected into a Vec only to join them with one space. The Vec retains every token before writing the output string.",
                    "Consider appending tokens and separators directly to one String. Preserve split_whitespace's Unicode behavior and avoid unconditional large reservations for mostly-whitespace input.",
                );
            }
        }

        if self.loop_depth > 0 && method == "shrink_to_fit" && item.args.is_empty() {
            self.add(
                item.span().start().line,
                RUST_REPEATED_SHRINK_TO_FIT,
                "Collection Shrink Inside a Loop",
                Severity::Medium,
                "A shrink_to_fit() call occurs inside a repeatedly evaluated loop region. Shrinking a reusable collection may cause allocation churn or copying; the receiver type and actual capacity changes are not resolved.",
                "Keep capacity for repeated use where memory bounds permit. Shrink at an explicit lifecycle boundary unless releasing memory during each iteration is intentional and justified.",
            );
        }

        if self.loop_depth > 0
            && method == "remove"
            && item.args.len() == 1
            && item.turbofish.is_none()
            && item.args.first().is_some_and(is_zero)
        {
            self.add(
                item.span().start().line,
                RUST_VEC_FRONT_REMOVE,
                "Front Removal Inside a Loop",
                Severity::Medium,
                "A remove(0) call occurs inside a loop. For Vec and other shifting collections, repeated front removal moves the remaining elements on every iteration and can become quadratic. Receiver types are not resolved.",
                "For queue behavior use VecDeque::pop_front; for batch consumption use drain or a cursor over the existing Vec. Confirm the receiver type and required ordering before changing it.",
            );
        }

        if matches!(
            method.as_str(),
            "assume_init"
                | "assume_init_read"
                | "assume_init_ref"
                | "assume_init_mut"
                | "assume_init_drop"
        ) {
            self.add(
                item.span().start().line,
                RUST_MAYBEUNINIT_PROOF,
                "MaybeUninit Assume-Initialized Operation",
                Severity::High,
                format!("The unsafe '{method}' operation requires proof that the value or selected elements are initialized and valid for their target type on every path."),
                "Track initialization state across success, error, and panic paths; ensure only initialized elements are read or dropped, and call assume_init only after the complete validity invariant is established.",
            );
        }

        if matches!(method.as_str(), "get_unchecked_mut" | "map_unchecked_mut")
            && receiver_mentions_pin(&item.receiver)
        {
            self.add(
                item.span().start().line,
                RUST_PIN_UNSAFE_PROJECTION,
                "Unchecked Pin Projection",
                Severity::High,
                format!("The '{method}' operation can violate pinning guarantees if a structurally pinned field is moved or exposed with an invalid lifetime."),
                "Prefer safe pin projection or a reviewed projection abstraction. For manual projection, document structural pinning, movable fields, and Drop invariants and verify every unsafe precondition.",
            );
        }

        visit::visit_expr_method_call(self, item);
    }

    fn visit_expr_await(&mut self, item: &'ast syn::ExprAwait) {
        if is_test_item(&item.attrs) {
            return;
        }
        if self.query_rules
            && self.loop_depth > 0
            && let Some(line) = multiline_entity_query(item)
        {
            self.add(
                line,
                BATCH_QUERY,
                "Transactional Batching",
                Severity::High,
                "Suspected N+1 query: an awaited entity query is inside a repeated body. Review whether each iteration needs a separate round trip.",
                "Consider a bounded batch before the per-item loop; preserve tenant scope, transaction semantics and ordering.",
            );
        }
        if let Expr::Async(block) = strip_parens(&item.base)
            && block.attrs.is_empty()
            && block.capture.is_none()
            && constant_tail(&block.block).is_some()
        {
            self.add(
                item.span().start().line,
                RUST_IMMEDIATE_CONSTANT_ASYNC,
                "Constant Async Block Immediately Awaited",
                Severity::Medium,
                "An async block without move capture returns only a literal or unit and is immediately awaited. No suspension or deferred work is visible.",
                "Consider using the value directly if a future boundary is unnecessary. Preserve explicit async context and any intentional evaluation semantics.",
            );
        }
        if let Expr::Call(call) = strip_parens(&item.base)
            && call.attrs.is_empty()
            && single_argument_call(
                &item.base,
                &["Box::pin", "std::boxed::Box::pin", "alloc::boxed::Box::pin"],
            )
            && matches!(call.args.first().map(strip_parens), Some(Expr::Async(block)) if block.attrs.is_empty())
        {
            self.add(
                item.span().start().line,
                RUST_BOXED_ASYNC_IMMEDIATE_AWAIT,
                "Boxed Async Block Immediately Awaited",
                Severity::Medium,
                "A concrete async block is placed in Box::pin and directly awaited, with no visible storage, type erasure or intervening pin-dependent operation.",
                "Consider directly awaiting the async block if boxing is not needed for recursion, future size or an external contract. Do not remove boxing required to make a recursive future finite-sized.",
            );
        }
        if let Expr::Call(call) = strip_parens(&item.base)
            && is_tokio_spawn(call)
            && self.retained_storage_spawn
                != Some((call.span().start().line, call.span().start().column))
        {
            self.add(
                call.span().start().line,
                RUST_UNNECESSARY_TASK_SPAWN,
                "Spawn Immediately Awaited",
                Severity::Medium,
                "A Tokio spawn call is immediately awaited rather than allowing the caller to continue independently. This introduces a task boundary and may be avoidable.",
                "Consider awaiting the future directly only when independent scheduling, task-local context, panic isolation, cancellation and JoinError semantics are not required.",
            );
        }
        visit::visit_expr_await(self, item);
    }

    fn visit_expr_call(&mut self, item: &'ast ExprCall) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_lookup_absence_wrap(item);
        if matches!(strip_parens(&item.func), Expr::Path(_)) {
            self.check_boolean_arguments(&item.args);
        }
        if let Expr::Path(function) = item.func.as_ref() {
            let path = &function.path;
            if function.qself.is_none() {
                if self.async_context
                    && item.args.len() == 1
                    && path_matches(path, &["std::thread::sleep"])
                {
                    self.add(item.span().start().line, SYNC_SLEEP_AWAIT, "Sync Sleep in Async Code",
                        Severity::Critical,
                        "Blocking sleep appears in an async function. Verify which thread executes it.",
                        "Use tokio::time::sleep(duration).await on executor workers.");
                }
                if self.async_context
                    && path_matches(
                        path,
                        &[
                            "std::fs::read",
                            "std::fs::read_to_string",
                            "std::fs::write",
                            "std::fs::remove_file",
                            "std::fs::remove_dir",
                            "std::fs::remove_dir_all",
                            "std::fs::create_dir",
                            "std::fs::create_dir_all",
                            "std::fs::copy",
                            "std::fs::rename",
                            "std::fs::File::open",
                            "std::fs::File::create",
                        ],
                    )
                {
                    self.add(item.span().start().line, BLOCKING_IO_IN_ASYNC, "Blocking I/O in Async Code",
                        Severity::High,
                        "Synchronous std::fs I/O appears directly in an async body. Verify whether this blocks an executor worker.",
                        "Use tokio::fs or execute blocking filesystem operations inside tokio::task::spawn_blocking.");
                }
                if self.loop_depth > 0 {
                    if item.args.len() == 1
                        && path_matches(
                            path,
                            &[
                                "std::fs::read",
                                "std::fs::read_to_string",
                                "std::fs::File::open",
                                "tokio::fs::read",
                                "tokio::fs::read_to_string",
                                "tokio::fs::File::open",
                            ],
                        )
                        && item.args.first().is_some_and(string_literal)
                    {
                        self.add(
                            item.span().start().line,
                            RUST_REPEATED_FILE_READ,
                            "Fixed File Path Read or Open in Loop",
                            Severity::Medium,
                            "A qualified file read or open uses the same literal path in a repeated region. This may repeatedly open or read unchanged data.",
                            "Review whether a reusable handle or cached snapshot preserves freshness, cursor state, file replacement and error semantics. Retain repeated reads for deliberate polling or mutable inputs.",
                        );
                    }
                    if item.args.len() == 1
                        && path_matches(
                            path,
                            &[
                                "std::fs::File::sync_all",
                                "std::fs::File::sync_data",
                                "tokio::fs::File::sync_all",
                                "tokio::fs::File::sync_data",
                            ],
                        )
                    {
                        self.add(
                            item.span().start().line,
                            RUST_FILE_SYNC_IN_LOOP,
                            "File Durability Sync in Loop",
                            Severity::Medium,
                            "A qualified File::sync_all or sync_data call occurs in a repeated region. Each synchronization may incur substantial I/O latency.",
                            "Review batching only if the durability, acknowledgement and crash-recovery contract permits it. Never replace a required durability boundary with flush or remove it solely for throughput.",
                        );
                    }
                    if item.args.len() == 1
                        && path_matches(path, &["reqwest::get", "reqwest::blocking::get"])
                    {
                        self.add(
                            item.span().start().line,
                            CLIENT_PER_REQUEST,
                            "HTTP Convenience Request in Loop",
                            Severity::Medium,
                            "A qualified reqwest get convenience function is repeatedly evaluated instead of using a visible shared client.",
                            "Review reuse of a configured Client and its connection pool while preserving isolation, request configuration and lifecycle.",
                        );
                    }
                    if item.args.len() == 1
                        && path_matches(path, &["regex::Regex::new", "regex::bytes::Regex::new"])
                        && item.args.first().is_some_and(string_literal)
                    {
                        self.add(
                            item.span().start().line,
                            RUST_REGEX_COMPILE_IN_LOOP,
                            "Constant Regex Compiled in Loop",
                            Severity::Medium,
                            "A qualified regex constructor receives a string literal in a repeatedly evaluated region. Compiling the same pattern can repeatedly consume CPU and allocate.",
                            "Compile once outside the loop or use a suitably owned lazy regex when the pattern and error-handling contract are invariant.",
                        );
                    }
                    if item.args.is_empty()
                        && path_matches(
                            path,
                            &[
                                "reqwest::Client::builder",
                                "reqwest::blocking::Client::builder",
                            ],
                        )
                    {
                        self.add(
                            item.span().start().line,
                            CLIENT_PER_REQUEST,
                            "HTTP Client Builder Created in Loop",
                            Severity::Medium,
                            "A qualified reqwest Client::builder call is repeatedly evaluated. If each builder constructs a client, connection pools and related resources may be repeatedly recreated.",
                            "Reuse a client configured at an appropriate lifecycle boundary when configuration is invariant. Keep distinct clients where isolation or configuration requires them.",
                        );
                    }
                    if item.args.len() == 1
                        && path_matches(
                            path,
                            &["std::io::Write::flush", "tokio::io::AsyncWriteExt::flush"],
                        )
                    {
                        self.add(
                            item.span().start().line,
                            RUST_FLUSH_IN_LOOP,
                            "Explicit Writer Flush in Loop",
                            Severity::Medium,
                            "A qualified writer flush is called in a repeated loop region. Flushing per iteration may defeat buffering or introduce extra synchronization or I/O.",
                            "Review the required visibility, framing and durability contract. Batch flushes only when that contract allows it; flush is not a substitute for durable synchronization.",
                        );
                    }
                    if (item.args.len() == 1 && path_matches(path, &["tokio::time::interval"]))
                        || (item.args.len() == 2
                            && path_matches(path, &["tokio::time::interval_at"]))
                    {
                        self.add(
                            item.span().start().line,
                            RUST_INTERVAL_RECREATED_IN_LOOP,
                            "Periodic Timer Created in Loop",
                            Severity::Medium,
                            "A Tokio interval is constructed in a repeated region. Recreating it resets its timing state instead of advancing an existing periodic timer.",
                            "For a periodic cadence, own the interval outside the loop and advance it with tick. Use a new timer when reset semantics are intentional.",
                        );
                    }
                }
                if item.args.len() == 2
                    && let Some(reader) = item.args.first()
                    && ((path_matches(
                        path,
                        &[
                            "std::io::Read::read_to_end",
                            "std::io::Read::read_to_string",
                        ],
                    ) && direct_sync_reader(reader))
                        || (path_matches(
                            path,
                            &[
                                "tokio::io::AsyncReadExt::read_to_end",
                                "tokio::io::AsyncReadExt::read_to_string",
                            ],
                        ) && direct_async_reader(reader)))
                {
                    self.report_full_stream_buffer(item.span().start().line);
                }
                if item.args.len() == 1
                    && path_matches(path, &["std::io::Read::bytes"])
                    && item.args.first().is_some_and(direct_file_open)
                {
                    self.add(
                        item.span().start().line,
                        RUST_UNBUFFERED_FILE_BYTES,
                        "Byte Iterator Directly Over File",
                        Severity::Medium,
                        "A standard Read::bytes iterator directly owns a newly opened File without visible buffering. Individual byte reads can cause excessive system calls.",
                        "Use BufReader or a chunked read loop while preserving streaming and error semantics. Keep byte-level reading when its cost is justified.",
                    );
                }
            }
            if function.qself.is_none() && item.attrs.is_empty() {
                if item.args.len() == 1
                    && let Some((input_unit, output_unit)) = item
                        .args
                        .first()
                        .and_then(|argument| mismatched_duration_units(path, argument))
                {
                    self.add(
                        item.span().start().line,
                        RUST_DURATION_UNIT_MISMATCH,
                        "Duration Reconstructed With Different Units",
                        Severity::High,
                        format!("A qualified Duration accessor returns {input_unit}, but its value is passed directly to a constructor expecting {output_unit}, without a unit conversion."),
                        "Use the existing Duration, match the accessor and constructor units, or perform an explicit checked conversion. Review any integer cast and intended loss of sub-unit precision.",
                    );
                }
                if item.args.len() == 2
                    && path_matches(
                        path,
                        &[
                            "std::alloc::Layout::from_size_align",
                            "core::alloc::Layout::from_size_align",
                            "alloc::alloc::Layout::from_size_align",
                        ],
                    )
                    && item.args.first().is_some_and(unchecked_size_product)
                {
                    self.add(
                        item.span().start().line,
                        RUST_UNCHECKED_ALLOCATION_SIZE,
                        "Allocation Layout Size Multiplied Before Validation",
                        Severity::High,
                        "A dynamic count is multiplied by size_of directly in Layout::from_size_align. The constructor checks the resulting layout, not an overflow in the prior arithmetic.",
                        "Use Layout::array for a typed array where appropriate, or checked_mul and propagate overflow before creating the layout. Keep direct multiplication only with a proven bound.",
                    );
                }
            }
            if function.qself.is_none()
                && item.args.len() == 1
                && item
                    .args
                    .first()
                    .is_some_and(|arg| json_round_trip(path, arg))
            {
                self.add(
                    item.span().start().line,
                    RUST_JSON_ROUND_TRIP,
                    "Immediate JSON Serialization Round Trip",
                    Severity::Medium,
                    "A qualified serde_json serializer result is immediately deserialized in the matching representation. This materializes a JSON intermediate and may allocate or lose representation details.",
                    "Review whether an explicit typed conversion can preserve the same validation and semantics. Keep JSON round trips when serialization behavior, schema adaptation or protocol validation is intentional.",
                );
            }
            if function.qself.is_none()
                && item.args.len() == 2
                && path_matches(path, &["tokio::time::timeout", "tokio::time::timeout_at"])
                && item.args.iter().nth(1).is_some_and(is_blocking_spawn)
            {
                self.report_blocking_task_cancellation(item.span().start().line);
            }
            if function.qself.is_none()
                && item.args.is_empty()
                && path_matches(
                    path,
                    &[
                        "tokio::sync::mpsc::unbounded_channel",
                        "futures::channel::mpsc::unbounded",
                        "futures_channel::mpsc::unbounded",
                        "std::sync::mpsc::channel",
                        "crossbeam_channel::unbounded",
                        "crossbeam::channel::unbounded",
                        "flume::unbounded",
                        "async_channel::unbounded",
                    ],
                )
            {
                self.add(
                    item.span().start().line,
                    RUST_UNBOUNDED_CHANNEL,
                    "Unbounded Channel Constructor",
                    Severity::Medium,
                    "A qualified unbounded channel constructor has no channel-local capacity limit. An independent admission policy or a bounded producer may still constrain queued memory.",
                    "Verify an enforceable external bound or use a bounded channel and an explicit full-queue policy. Measure queue growth with a slow consumer.",
                );
            }
            if function.qself.is_none() && self.loop_depth > 0 {
                if item.args.is_empty() && path_matches(path, &["tokio::runtime::Runtime::new"]) {
                    self.add(
                        item.span().start().line,
                        RUST_RUNTIME_CREATION_IN_LOOP,
                        "Tokio Runtime Created in Loop",
                        Severity::Medium,
                        "A qualified Tokio Runtime::new call is repeatedly evaluated in a loop. Runtime construction can create scheduler resources and worker threads.",
                        "Review whether an existing runtime can be reused at the owning lifecycle boundary. Keep deliberate isolated runtimes when their shutdown and isolation contracts require them.",
                    );
                }
                if item.args.len() == 1 && path_matches(path, &["std::thread::spawn"]) {
                    self.add(
                        item.span().start().line,
                        RUST_THREAD_SPAWN_IN_LOOP,
                        "OS Thread Spawned in Loop",
                        Severity::Medium,
                        "A qualified std::thread::spawn call is repeatedly evaluated. The input size, concurrent thread count, and join policy are not resolved.",
                        "Verify bounded admission and thread lifecycle. Consider a bounded worker pool or scoped threads when appropriate; do not replace intentional independent threads blindly.",
                    );
                }
            }
            if function.qself.is_none()
                && item.args.len() == 1
                && let Some(argument) = item.args.first()
            {
                if path_matches(path, &["std::mem::forget", "core::mem::forget"])
                    && let Expr::Call(constructor) = strip_parens(argument)
                    && let Expr::Path(owner) = constructor.func.as_ref()
                    && owner.qself.is_none()
                    && constructor.args.len() == 1
                    && matches!(known_path(&owner.path, true), Some("Box" | "Rc" | "Arc"))
                {
                    self.add(
                        item.span().start().line,
                        RUST_FORGOTTEN_FRESH_OWNER,
                        "Fresh Owning Value Forgotten",
                        Severity::Medium,
                        "A freshly constructed Box/Rc/Arc is immediately passed to mem::forget. Its destructor or reference-count release will not run.",
                        "Use normal ownership and destruction unless a deliberate process-lifetime leak is part of the contract. For FFI transfer, make ownership and the matching release operation explicit.",
                    );
                }
                if path_matches(
                    path,
                    &[
                        "ManuallyDrop::into_inner",
                        "std::mem::ManuallyDrop::into_inner",
                        "core::mem::ManuallyDrop::into_inner",
                    ],
                ) && single_argument_call(
                    argument,
                    &[
                        "ManuallyDrop::new",
                        "std::mem::ManuallyDrop::new",
                        "core::mem::ManuallyDrop::new",
                    ],
                ) {
                    self.add(
                        item.span().start().line,
                        RUST_REDUNDANT_MANUALLYDROP,
                        "ManuallyDrop Immediately Consumed",
                        Severity::Medium,
                        "ManuallyDrop::new is immediately consumed through into_inner, without an intervening operation that requires manual destruction control.",
                        "Consider using the original value directly, preserving type constraints and intentional destructor timing.",
                    );
                }
                if let Some(owner) = raw_owner_call(item, "from_raw")
                    && let Expr::Call(inner) = strip_parens(argument)
                    && raw_owner_call(inner, "into_raw") == Some(owner)
                {
                    self.add(
                        item.span().start().line,
                        RUST_RAW_OWNER_ROUND_TRIP,
                        "Immediate Raw Ownership Round Trip",
                        Severity::Medium,
                        format!("A conventional {owner}::into_raw result is immediately passed to the same owner's from_raw with no intervening pointer operation."),
                        "Consider retaining the original owner, provided types, allocator and ownership constraints are unchanged. Do not remove raw ownership boundaries that serve an explicit FFI or representation contract.",
                    );
                }
                if path_matches(
                    path,
                    &[
                        "MaybeUninit::assume_init",
                        "std::mem::MaybeUninit::assume_init",
                        "core::mem::MaybeUninit::assume_init",
                        "MaybeUninit::assume_init_read",
                        "std::mem::MaybeUninit::assume_init_read",
                        "core::mem::MaybeUninit::assume_init_read",
                    ],
                ) && fresh_uninitialized(argument)
                {
                    self.report_immediate_assume_init(item.span().start().line);
                }
                if path_matches(
                    path,
                    &[
                        "RefCell::into_inner",
                        "std::cell::RefCell::into_inner",
                        "core::cell::RefCell::into_inner",
                    ],
                ) && single_argument_call(
                    argument,
                    &[
                        "RefCell::new",
                        "std::cell::RefCell::new",
                        "core::cell::RefCell::new",
                    ],
                ) {
                    self.report_redundant_refcell(item.span().start().line);
                }
                if path_matches(
                    path,
                    &[
                        "Pin::into_inner",
                        "std::pin::Pin::into_inner",
                        "core::pin::Pin::into_inner",
                    ],
                ) && single_argument_call(
                    argument,
                    &["Pin::new", "std::pin::Pin::new", "core::pin::Pin::new"],
                ) {
                    self.add(
                        item.span().start().line,
                        RUST_REDUNDANT_PIN,
                        "Safe Pin Immediately Consumed",
                        Severity::Medium,
                        "A pointer is wrapped with safe Pin::new and immediately extracted with Pin::into_inner, without an intervening pinned operation.",
                        "Review whether the pointer can be used directly. Preserve type inference and any intended Unpin constraint. Do not remove pinning from a future or address-sensitive value that requires it.",
                    );
                }
                if let Some(primitive) = identity_primitive_from(path, argument) {
                    self.add(
                        item.span().start().line,
                        RUST_IDENTITY_CONVERSION,
                        "Primitive Identity Conversion",
                        Severity::Medium,
                        format!("A primitive {primitive}::from call receives a literal already explicitly of the same type."),
                        "Consider using the typed literal directly. Preserve any intentional conversion contract and do not simplify conversions between different types by spelling alone.",
                    );
                }
            }
            if self.async_context && function.qself.is_none() && is_executor_block_on(path) {
                self.add(
                    item.span().start().line,
                    RUST_BLOCK_ON_IN_ASYNC,
                    "Synchronous Executor Entry Inside Async Body",
                    Severity::High,
                    "A synchronous executor block_on function is called directly in an async body. Nested blocking can stall executor workers or conflict with runtime entry rules.",
                    "Await the future directly, or move genuinely synchronous orchestration to an appropriate outer runtime or blocking boundary. Verify the runtime and thread contract.",
                );
            }
            let last = path
                .segments
                .last()
                .map(|segment| segment.ident.to_string());

            if function.qself.is_none() && item.args.len() == 1 && is_box_leak(path) {
                self.add(
                    item.span().start().line,
                    RUST_LIFETIME_ESCAPE_HACK,
                    "Box::leak Lifetime Escape",
                    Severity::Medium,
                    "Box::leak removes the allocation from its normal owning Box and returns a reference into it. Unless the allocation is deliberately reclaimed through a separate owner, it remains allocated for the process lifetime; verify that this is not a workaround for an ordinary ownership or lifetime problem.",
                    "Prefer a value whose owner naturally outlives the borrow, a caller-managed owner, or a scoped arena. Keep Box::leak only for deliberate, bounded process-lifetime storage with an explicit ownership rationale.",
                );
            }

            if matches!(last.as_deref(), Some("transmute" | "transmute_copy")) {
                self.add(
                    item.span().start().line,
                    RUST_TRANSMUTE_OVERUSE,
                    "Raw Bit Reinterpretation",
                    Severity::High,
                    format!("A call to '{}' bypasses ordinary conversion and target-type validity checks. Verify size, alignment, provenance, aliasing, lifetime, and that the actual resulting value is valid for its target type.", last.as_deref().unwrap_or("transmute")),
                    "Prefer From/Into, TryFrom/TryInto, byte-order-aware parsing, or a representation-checked abstraction. Keep transmute only with a complete local safety proof.",
                );
            }

            if last.as_deref() == Some("zeroed") {
                self.add(
                    item.span().start().line,
                    RUST_ZEROED_INVALID_TYPE,
                    "Zero-Initialized Rust Value",
                    Severity::High,
                    "A zeroed() constructor is called. An all-zero bit pattern is not valid for every Rust type, including references, NonZero values, and many enums; the result type is not resolved.",
                    "Use a valid constructor or explicit MaybeUninit field initialization. Prove that the exact target type admits the all-zero representation before constructing it.",
                );
            }

            if matches!(
                last.as_deref(),
                Some(
                    "assume_init"
                        | "assume_init_read"
                        | "assume_init_ref"
                        | "assume_init_mut"
                        | "assume_init_drop"
                )
            ) {
                self.add(
                    item.span().start().line,
                    RUST_MAYBEUNINIT_PROOF,
                    "MaybeUninit Assume-Initialized Operation",
                    Severity::High,
                    "An assume_init operation is called. It is sound only when the exact target value satisfies its initialization and validity requirements on every path; padding need not be initialized.",
                    "Track exactly which elements are initialized and ensure cleanup drops only initialized elements. Prefer safe constructors unless the performance benefit justifies the unsafe proof.",
                );
            }

            if matches!(
                last.as_deref(),
                Some("new_unchecked" | "get_unchecked_mut" | "map_unchecked_mut")
            ) && path.segments.iter().any(|segment| segment.ident == "Pin")
            {
                self.add(
                    item.span().start().line,
                    RUST_PIN_UNSAFE_PROJECTION,
                    "Unchecked Pin Construction",
                    Severity::High,
                    "An unchecked Pin construction or projection is used. Verify address stability, structural pinning, lifetimes, and the contract of the exact operation.",
                    "Use safe pin construction or projection when possible. For manual operations document and enforce the full pinning and Drop invariants.",
                );
            }

            if path
                .segments
                .iter()
                .any(|segment| segment.ident == "LinkedList")
            {
                self.add(
                    item.span().start().line,
                    RUST_LINKEDLIST_LOCALITY,
                    "LinkedList Constructor",
                    Severity::Medium,
                    "A LinkedList constructor is used. Per-node allocation and pointer chasing often make it slower and less cache-friendly than Vec or VecDeque for ordinary sequence and queue workloads.",
                    "Prefer Vec for contiguous sequences or VecDeque for queue/deque operations unless measured workloads require node splicing or another linked-list-specific property.",
                );
            }

            self.check_boxed_collection(item);
        }

        visit::visit_expr_call(self, item);
    }

    fn visit_expr_assign(&mut self, item: &'ast syn::ExprAssign) {
        if is_test_item(&item.attrs) {
            return;
        }
        if self.loop_depth > 0 && format_rebuilds_prefix(&item.left, &item.right) {
            self.add(
                item.span().start().line,
                RUST_STRING_REBUILD_IN_LOOP,
                "Formatted String Rebuilt in Loop",
                Severity::Medium,
                "A repeated assignment uses format!(\"{}{}\", previous_value, suffix) to rebuild the same destination. For String accumulation, this can repeatedly copy the existing prefix.",
                "Consider appending to an existing String with write!, push_str or push when equivalent. Preserve formatting behavior, evaluation order and aliasing requirements.",
            );
        }
        visit::visit_expr_assign(self, item);
    }

    fn visit_expr_cast(&mut self, item: &'ast syn::ExprCast) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_cast(item);
        if item.attrs.is_empty()
            && float_cast_target(&item.ty)
            && !conditional_expression(&item.expr)
            && let Expr::Binary(division) = strip_parens(&item.expr)
            && division.attrs.is_empty()
            && matches!(&division.op, BinOp::Div(_))
            && literal_integer_fraction(&division.left, &division.right)
        {
            self.add(
                item.span().start().line,
                RUST_INTEGER_DIVISION_BEFORE_FLOAT,
                "Integer Division Truncates Before Floating Conversion",
                Severity::Medium,
                "A division of explicitly integer literal operands has a nonzero remainder, but only the already truncated result is cast to a floating-point type.",
                "If a fractional result is intended, convert the operands before division. Keep truncation when the integer quotient is part of the contract, and use exact arithmetic for money or other exact values.",
            );
        }
        visit::visit_expr_cast(self, item);
    }

    fn visit_expr_binary(&mut self, item: &'ast syn::ExprBinary) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_binary(item);
        if item.attrs.is_empty()
            && matches!(
                &item.op,
                BinOp::Eq(_)
                    | BinOp::Ne(_)
                    | BinOp::Lt(_)
                    | BinOp::Le(_)
                    | BinOp::Gt(_)
                    | BinOp::Ge(_)
            )
            && (explicit_nan(&item.left) || explicit_nan(&item.right))
        {
            self.add(
                item.span().start().line,
                RUST_NAN_COMPARISON,
                "Direct Comparison With NaN",
                Severity::High,
                "An ordinary floating-point comparison with an explicit NaN constant does not test whether a value is NaN. NaN is unordered, and even equality with itself is false.",
                "Use is_nan to test NaN, is_finite for finite-value requirements, or an explicit ordering policy when sorting. Preserve intentional IEEE comparison behavior.",
            );
        }
        if matches!(&item.op, BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Gt(_))
            && iterator_count(&item.left)
            && is_zero(&item.right)
            || matches!(&item.op, BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Lt(_))
                && is_zero(&item.left)
                && iterator_count(&item.right)
        {
            self.add(
                item.span().start().line,
                RUST_COUNT_FOR_EXISTENCE,
                "Iterator Count Used Only for Existence",
                Severity::Medium,
                "An explicit iterator count is compared with zero only to determine whether any element exists. Counting can traverse the entire iterator.",
                "Consider a short-circuiting next().is_some()/is_none() or any() when equivalent. Preserve required iterator exhaustion, predicate side effects and error handling.",
            );
        }
        if item.attrs.is_empty()
            && match &item.op {
                BinOp::Gt(_) => full_char_count_over_limit(&item.left, &item.right),
                BinOp::Lt(_) => full_char_count_over_limit(&item.right, &item.left),
                _ => false,
            }
        {
            self.add(
                item.span().start().line,
                RUST_CHAR_COUNT_FOR_LIMIT,
                "Full Character Count Used Only for a Maximum",
                Severity::Medium,
                "A direct chars().count() computes the entire Unicode scalar count only to test whether it exceeds the upper bound.",
                "Keep the same Unicode scalar limit. For long inputs, consider overflow-safe UTF-8 byte-length bounds or a bounded character scan, and measure near the limit before replacing count().",
            );
        }
        visit::visit_expr_binary(self, item);
    }

    fn visit_expr_struct(&mut self, item: &'ast syn::ExprStruct) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_struct(item);
        visit::visit_expr_struct(self, item);
    }

    fn visit_expr_block(&mut self, item: &'ast syn::ExprBlock) {
        if !is_test_item(&item.attrs) {
            visit::visit_expr_block(self, item);
        }
    }

    fn visit_arm(&mut self, item: &'ast syn::Arm) {
        if !is_test_item(&item.attrs) {
            visit::visit_arm(self, item);
        }
    }

    fn visit_expr_match(&mut self, item: &'ast syn::ExprMatch) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_match(item);
        visit::visit_expr_match(self, item);
    }

    fn visit_expr_if(&mut self, item: &'ast ExprIf) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_logic_if(item);
        if identical_constant_branches(item) {
            self.add(
                item.span().start().line,
                RUST_IDENTICAL_CONSTANT_BRANCHES,
                "Conditional Branches Return Identical Constants",
                Severity::Medium,
                "Both explicit branches of a conditional contain only the same literal or unit value. The condition cannot change the returned value, but evaluating it may still matter.",
                "Review whether a missing branch-specific behavior is intended. Simplify only when condition evaluation, moves and side effects are preserved.",
            );
        }
        if let Some(receiver) = immediate_same_key_insert(item) {
            self.add(
                item.span().start().line,
                RUST_HASHMAP_DOUBLE_LOOKUP,
                "contains_key Followed by Same-Key insert",
                Severity::Medium,
                format!("The same syntactic receiver '{receiver}' is checked with !contains_key and immediately inserted into using a matching simple key or its clone. This is a candidate for the entry API."),
                "Use entry(key).or_insert_with(...) or the appropriate Entry match when it preserves the branch and evaluation semantics. Receiver and key types, Clone behavior and aliasing are unresolved.",
            );
        }
        visit::visit_expr_if(self, item);
    }

    fn visit_type_path(&mut self, item: &'ast TypePath) {
        let Some(last) = item.path.segments.last() else {
            visit::visit_type_path(self, item);
            return;
        };
        let name = last.ident.to_string();

        if name == "LinkedList" {
            self.add(
                item.span().start().line,
                RUST_LINKEDLIST_LOCALITY,
                "LinkedList Type",
                Severity::Medium,
                "A LinkedList type is used. Per-node allocation and pointer chasing often make it slower and less cache-friendly than Vec or VecDeque for ordinary sequence and queue workloads.",
                "Prefer Vec for contiguous sequences or VecDeque for queue/deque operations unless measured workloads require node splicing or another linked-list-specific property.",
            );
        }

        if let Some(inner) = first_type_argument(&last.arguments) {
            if item.qself.is_none()
                && path_matches(&item.path, &["SmallVec", "smallvec::SmallVec"])
                && let Some(bytes) = fixed_array_size(inner).filter(|bytes| *bytes >= 1024)
            {
                self.add(
                    item.span().start().line,
                    RUST_SMALLVEC_OVERUSE,
                    "Large SmallVec Inline Capacity",
                    Severity::Medium,
                    format!("The SmallVec type specifies {bytes} bytes of fixed-width primitive inline element storage. This is not the measured size of the complete type."),
                    "Review observed length distributions and containing-type layout. Prefer a smaller inline capacity or Vec if the inline footprint outweighs allocation savings.",
                );
            }
            let outer = known_type_path(item);
            let inner_known = known_type(inner);
            if matches!(outer, Some("Box" | "Rc" | "Arc"))
                && matches!(inner_known, Some("Box" | "Rc" | "Arc"))
            {
                self.add(
                    item.span().start().line,
                    RUST_UNNECESSARY_NESTED_INDIRECTION,
                    "Nested Owning Pointer Types",
                    Severity::Medium,
                    "A Box, Rc, or Arc directly wraps another owning pointer. This can add dependent memory loads or allocations; representation and ownership contracts may require the layers.",
                    "Review whether one ownership layer can express the same contract. Preserve unsizing, address stability, recursive representation, and independently shared lifetimes.",
                );
            }
            let inner_name = simple_type_name(inner);
            let redundant = (name == "Box"
                && matches!(inner_name.as_deref(), Some("Vec" | "String")))
                || (name == "Vec" && inner_name.as_deref() == Some("Box"));
            if redundant {
                self.add(
                    item.span().start().line,
                    RUST_UNNECESSARY_BOXING,
                    "Redundant Collection Heap Indirection",
                    Severity::Medium,
                    format!("The type uses {name}<{}>, adding a heap indirection around a collection or boxing every element. Confirm that recursive layout, stable address, dynamic dispatch, or an explicit API contract does not require it.", inner_name.as_deref().unwrap_or("unknown")),
                    "Prefer Vec<T> or String directly where their existing heap allocation is sufficient. For Vec<Box<T>>, keep per-element boxes only when independently sized or address-stable elements are required.",
                );
            }
        }

        visit::visit_type_path(self, item);
    }

    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        if self.loop_depth > 0
            && path_matches(
                &item.path,
                &[
                    "tracing::trace",
                    "tracing::debug",
                    "tracing::info",
                    "tracing::warn",
                    "tracing::error",
                    "log::trace",
                    "log::debug",
                    "log::info",
                    "log::warn",
                    "log::error",
                ],
            )
            && let Ok(args) = item.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
            && matches!(args.first(), Some(Expr::Lit(value)) if matches!(&value.lit, Lit::Str(_)))
            && args.iter().skip(1).any(|arg| {
                matches!(strip_parens(arg), Expr::Macro(value)
                if path_matches(&value.mac.path, &["format", "std::format", "alloc::format"]))
            })
        {
            self.add(
                item.span().start().line,
                RUST_ALLOCATING_TELEMETRY_HOTPATH,
                "Temporary Formatted String in Loop Telemetry",
                Severity::Medium,
                "A qualified log or tracing macro in a repeated loop region receives a nested format! argument. Formatting may allocate a temporary String whenever the event is enabled and evaluated.",
                "Prefer direct formatting arguments, structured fields, or lazy format_args! when equivalent. Measure event frequency and preserve required audit and error context.",
            );
        }
        visit::visit_macro(self, item);
    }

    fn visit_expr_unsafe(&mut self, item: &'ast syn::ExprUnsafe) {
        if is_test_item(&item.attrs) {
            return;
        }
        let line = item.span().start().line;
        if trivial_unsafe_block(&item.block) {
            self.add(
                line,
                RUST_REDUNDANT_UNSAFE_BLOCK,
                "Unsafe Block Contains Only Literal or No Statements",
                Severity::Medium,
                "An unsafe block is empty or contains only an ordinary literal expression. No unsafe operation is visible in this narrow syntax.",
                "Remove the unnecessary unsafe wrapper while preserving the block's expression and scope. Do not apply this rule to unresolved calls or macro expansions.",
            );
        } else if !self
            .has_nearby_safety_comment(line, item.block.brace_token.span.close().start().line)
        {
            self.add(
                line,
                RUST_UNSAFE_BLOCK_INVARIANT,
                "Unsafe Block Without Nearby SAFETY Rationale",
                Severity::Medium,
                "An unsafe block has no nearby SAFETY: comment in the surrounding source lines. This is an auditability candidate, not proof that the operation is unsound.",
                "Add a concise // SAFETY: explanation immediately adjacent to the block that states the exact validity, alignment, aliasing, initialization, lifetime, or thread-safety invariant being relied upon.",
            );
        }
        visit::visit_expr_unsafe(self, item);
    }
}

// SourceLine.comment contains only lexically identified comment bytes.
// A conventional leading label is distinct from a mention of the label
// elsewhere in prose, including incomplete rationale markers.
fn has_safety_rationale_marker(comment: &str) -> bool {
    let comment = comment.trim_start();
    let text = comment
        .strip_prefix("//")
        .or_else(|| comment.strip_prefix("/*"))
        .or_else(|| comment.strip_prefix('*'))
        .unwrap_or(comment)
        .trim_start();
    text.get(..7)
        .is_some_and(|label| label.eq_ignore_ascii_case("SAFETY:"))
}

fn raw_owner_call(call: &ExprCall, operation: &str) -> Option<&'static str> {
    let Expr::Path(function) = call.func.as_ref() else {
        return None;
    };
    if function.qself.is_some()
        || call.args.len() != 1
        || function.path.segments.last()?.ident != operation
    {
        return None;
    }
    let owner = function
        .path
        .segments
        .iter()
        .take(function.path.segments.len().checked_sub(1)?)
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    match owner.as_str() {
        "Box" | "std::boxed::Box" | "alloc::boxed::Box" => Some("Box"),
        "Rc" | "std::rc::Rc" | "alloc::rc::Rc" => Some("Rc"),
        "Arc" | "std::sync::Arc" | "alloc::sync::Arc" => Some("Arc"),
        _ => None,
    }
}

fn fresh_uninitialized(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Call(call) if call.args.is_empty()
        && matches!(call.func.as_ref(), Expr::Path(function) if function.qself.is_none()
            && path_matches(&function.path, &["MaybeUninit::uninit", "std::mem::MaybeUninit::uninit", "core::mem::MaybeUninit::uninit"])))
}

fn repeated_zero_fill(pair: &[syn::Stmt]) -> Option<usize> {
    let [
        syn::Stmt::Local(local),
        syn::Stmt::Expr(Expr::MethodCall(fill), Some(_)),
    ] = pair
    else {
        return None;
    };
    if !local.attrs.is_empty()
        || !fill.attrs.is_empty()
        || fill.method != "fill"
        || fill.args.len() != 1
        || fill.turbofish.is_some()
        || !fill.args.first().is_some_and(is_zero)
    {
        return None;
    }
    let syn::Pat::Ident(binding) = &local.pat else {
        return None;
    };
    if binding.mutability.is_none()
        || binding.by_ref.is_some()
        || binding.subpat.is_some()
        || local_path_name(&fill.receiver) != Some(&binding.ident)
    {
        return None;
    }
    let Expr::Repeat(repeat) = strip_parens(&local.init.as_ref()?.expr) else {
        return None;
    };
    if !repeat.attrs.is_empty()
        || literal_length(&repeat.len)? == 0
        || !matches!(strip_parens(&repeat.expr), Expr::Lit(literal)
            if matches!(&literal.lit, Lit::Int(number) if number.suffix() == "u8"
                && number.base10_parse::<u8>().ok() == Some(0)))
    {
        return None;
    }
    Some(fill.span().start().line)
}

fn trivial_unsafe_block(block: &syn::Block) -> bool {
    block.stmts.is_empty()
        || matches!(block.stmts.as_slice(), [syn::Stmt::Expr(Expr::Lit(literal), _)]
            if literal.attrs.is_empty())
}

fn collect_duplicate_bounds(
    parameter: &str,
    constraints: &Punctuated<TypeParamBound, Token![+]>,
    seen: &mut BTreeSet<(String, String)>,
    duplicates: &mut Vec<(usize, String, String)>,
) {
    for constraint in constraints {
        let name = match constraint {
            TypeParamBound::Lifetime(lifetime) => format!("'{}", lifetime.ident),
            TypeParamBound::Trait(bound)
                if bound.lifetimes.is_none()
                    && bound.maybe.is_none()
                    && bound.modifiers.require_empty().is_ok()
                    && bound
                        .path
                        .segments
                        .iter()
                        .all(|segment| matches!(&segment.arguments, PathArguments::None)) =>
            {
                let path = bound
                    .path
                    .segments
                    .iter()
                    .map(|segment| segment.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                if bound.path.leading_colon.is_some() {
                    format!("::{path}")
                } else {
                    path
                }
            }
            _ => continue,
        };
        if !seen.insert((parameter.to_owned(), name.clone())) {
            duplicates.push((constraint.span().start().line, parameter.to_owned(), name));
        }
    }
}

// This is an error-semantics observation, not the compiler-owned eager
// fallback allocation lint. Restrict it to the empty JSON entry witnesses.
fn empty_serialized_entry(expression: &Expr) -> Option<usize> {
    let Expr::MethodCall(fallback) = strip_parens(expression) else {
        return None;
    };
    if conditional_expression(expression)
        || fallback.turbofish.is_some()
        || !single_argument_call(&fallback.receiver, &["serde_json::to_value"])
    {
        return None;
    }
    let empty = if fallback.method == "unwrap_or_default" && fallback.args.is_empty() {
        true
    } else if fallback.method == "unwrap_or" && fallback.args.len() == 1 {
        match strip_parens(&fallback.args[0]) {
            Expr::Path(path) => {
                path.qself.is_none()
                    && path_matches(&path.path, &["Value::Null", "serde_json::Value::Null"])
            }
            Expr::Call(array) if array.args.len() == 1 => {
                let Expr::Path(path) = strip_parens(&array.func) else {
                    return None;
                };
                if path.qself.is_some()
                    || !path_matches(&path.path, &["Value::Array", "serde_json::Value::Array"])
                {
                    return None;
                }
                let Expr::Call(vec) = strip_parens(&array.args[0]) else {
                    return None;
                };
                vec.args.is_empty()
                    && matches!(strip_parens(&vec.func), Expr::Path(path) if path.qself.is_none()
                        && path_matches(&path.path, &["Vec::new", "std::vec::Vec::new", "alloc::vec::Vec::new"]))
            }
            _ => false,
        }
    } else {
        false
    };
    empty.then_some(fallback.method.span().start().line)
}

fn single_argument_call(expression: &Expr, candidates: &[&str]) -> bool {
    !conditional_expression(expression)
        && matches!(strip_parens(expression), Expr::Call(call)
        if call.attrs.is_empty() && call.args.len() == 1
            && matches!(call.func.as_ref(), Expr::Path(path)
                if path.qself.is_none() && path_matches(&path.path, candidates)))
}

fn identity_primitive_from<'a>(path: &Path, expression: &'a Expr) -> Option<&'a str> {
    let Expr::Lit(literal) = strip_parens(expression) else {
        return None;
    };
    let primitive = match &literal.lit {
        Lit::Int(number) => number.suffix(),
        Lit::Float(number) => number.suffix(),
        Lit::Bool(_) => "bool",
        Lit::Char(_) => "char",
        Lit::Byte(_) => "u8",
        _ => return None,
    };
    if !matches!(
        primitive,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
    ) {
        return None;
    }
    let bare = format!("{primitive}::from");
    let std = format!("std::primitive::{primitive}::from");
    let core = format!("core::primitive::{primitive}::from");
    path_matches(path, &[bare.as_str(), std.as_str(), core.as_str()]).then_some(primitive)
}

#[derive(Default)]
struct DropRisks {
    blocking: Vec<usize>,
    panicking: Vec<usize>,
}

impl<'ast> Visit<'ast> for DropRisks {
    fn visit_expr(&mut self, expression: &'ast Expr) {
        if !is_test_item(expression_attributes(expression)) {
            visit::visit_expr(self, expression);
        }
    }

    fn visit_stmt(&mut self, statement: &'ast syn::Stmt) {
        if !is_test_item(statement_attributes(statement)) {
            visit::visit_stmt(self, statement);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !is_test_item(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    // A nested item, closure or future is not necessarily executed by Drop.
    fn visit_item(&mut self, _: &'ast syn::Item) {}
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !is_test_item(&local.attrs) {
            visit::visit_local(self, local);
        }
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if !is_test_item(&call.attrs)
            && let Expr::Path(function) = call.func.as_ref()
            && function.qself.is_none()
        {
            let path = &function.path;
            if is_executor_block_on(path)
                || blocking_filesystem_path(path)
                || path_matches(
                    path,
                    &[
                        "std::thread::sleep",
                        "std::thread::park",
                        "std::thread::park_timeout",
                        "std::thread::JoinHandle::join",
                        "std::sync::Mutex::lock",
                        "std::sync::RwLock::read",
                        "std::sync::RwLock::write",
                    ],
                )
            {
                self.blocking.push(call.span().start().line);
            }
            if path_matches(path, &["std::panic::panic_any"]) {
                self.panicking.push(call.span().start().line);
            }
        }
        if !is_test_item(&call.attrs) {
            visit::visit_expr_call(self, call);
        }
    }

    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        if let Some(last) = item.path.segments.last()
            && (item.path.segments.len() == 1
                || path_matches(
                    &item.path,
                    &[
                        "std::panic",
                        "core::panic",
                        "std::assert",
                        "core::assert",
                        "std::assert_eq",
                        "core::assert_eq",
                        "std::assert_ne",
                        "core::assert_ne",
                        "std::debug_assert",
                        "core::debug_assert",
                        "std::debug_assert_eq",
                        "core::debug_assert_eq",
                        "std::debug_assert_ne",
                        "core::debug_assert_ne",
                        "std::todo",
                        "core::todo",
                        "std::unimplemented",
                        "core::unimplemented",
                        "std::unreachable",
                        "core::unreachable",
                    ],
                ))
            && super::panic_macro(&last.ident.to_string()).is_some()
        {
            self.panicking.push(item.span().start().line);
        }
    }

    fn visit_expr_macro(&mut self, item: &'ast syn::ExprMacro) {
        if !is_test_item(&item.attrs) {
            visit::visit_expr_macro(self, item);
        }
    }

    fn visit_stmt_macro(&mut self, item: &'ast syn::StmtMacro) {
        if !is_test_item(&item.attrs) {
            visit::visit_stmt_macro(self, item);
        }
    }
}

fn blocking_filesystem_path(path: &Path) -> bool {
    path_matches(
        path,
        &[
            "std::fs::read",
            "std::fs::read_to_string",
            "std::fs::write",
            "std::fs::File::open",
            "std::fs::File::create",
            "std::fs::File::sync_all",
            "std::fs::File::sync_data",
            "std::fs::metadata",
            "std::fs::symlink_metadata",
            "std::fs::read_dir",
            "std::fs::remove_file",
            "std::fs::remove_dir",
            "std::fs::remove_dir_all",
            "std::fs::create_dir",
            "std::fs::create_dir_all",
            "std::fs::copy",
            "std::fs::rename",
            "std::fs::canonicalize",
        ],
    )
}

// Historical runtime layout inventory: even after read_dir itself
// succeeds, each iterator item is Result<DirEntry>. Only an explicit
// standard constructor with immediate propagation and Result::ok is
// attributed; generic iterator adapters and aliases are not inferred.
fn discarded_directory_entries(call: &ExprMethodCall) -> Option<usize> {
    if call.method != "filter_map"
        || !call.attrs.is_empty()
        || call.turbofish.is_some()
        || call.args.len() != 1
    {
        return None;
    }
    let Expr::Path(mapper) = strip_parens(call.args.first()?) else {
        return None;
    };
    if !mapper.attrs.is_empty()
        || mapper.qself.is_some()
        || !path_matches(
            &mapper.path,
            &[
                "Result::ok",
                "std::result::Result::ok",
                "core::result::Result::ok",
            ],
        )
        || !mapper
            .path
            .segments
            .iter()
            .all(|segment| segment.arguments.is_empty())
    {
        return None;
    }
    let Expr::Try(open) = strip_parens(&call.receiver) else {
        return None;
    };
    if !open.attrs.is_empty() {
        return None;
    }
    let read = match strip_parens(&open.expr) {
        Expr::MethodCall(mapped)
            if mapped.method == "map_err"
                && mapped.attrs.is_empty()
                && mapped.turbofish.is_none()
                && mapped.args.len() == 1 =>
        {
            strip_parens(&mapped.receiver)
        }
        expression => expression,
    };
    single_argument_call(read, &["std::fs::read_dir"]).then(|| read.span().start().line)
}

fn qualified_fallible_io(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Call(call)
        if matches!(call.func.as_ref(), Expr::Path(function)
            if function.qself.is_none() && blocking_filesystem_path(&function.path)))
}

fn direct_std_command(mut expression: &Expr) -> bool {
    loop {
        if conditional_expression(expression) {
            return false;
        }
        match strip_parens(expression) {
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && matches!(
                        call.method.to_string().as_str(),
                        "arg"
                            | "args"
                            | "env"
                            | "envs"
                            | "env_remove"
                            | "env_clear"
                            | "current_dir"
                            | "stdin"
                            | "stdout"
                            | "stderr"
                    ) =>
            {
                expression = &call.receiver;
            }
            _ => return single_argument_call(expression, &["std::process::Command::new"]),
        }
    }
}

fn is_blocking_spawn(expression: &Expr) -> bool {
    single_argument_call(expression, &["tokio::task::spawn_blocking"])
        || matches!(strip_parens(expression), Expr::Call(call)
            if call.args.len() == 2
                && matches!(call.func.as_ref(), Expr::Path(function)
                    if function.qself.is_none() && path_matches(&function.path, &["tokio::runtime::Handle::spawn_blocking"])))
}

fn direct_poison_extractor(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Path(path) if path.qself.is_none()
        && path_matches(&path.path, &["std::sync::PoisonError::into_inner", "PoisonError::into_inner"]))
}

#[derive(Default)]
struct PossibleSuspension {
    found: bool,
}

impl<'ast> Visit<'ast> for PossibleSuspension {
    fn visit_expr_await(&mut self, _: &'ast syn::ExprAwait) {
        self.found = true;
    }

    fn visit_macro(&mut self, _: &'ast syn::Macro) {
        self.found = true;
    }
}

fn spin_only_block(block: &syn::Block) -> bool {
    if block.stmts.is_empty() {
        return true;
    }
    let [syn::Stmt::Expr(expression, _)] = block.stmts.as_slice() else {
        return false;
    };
    matches!(strip_parens(expression), Expr::Call(call) if call.args.is_empty()
        && matches!(call.func.as_ref(), Expr::Path(path) if path.qself.is_none()
            && path_matches(&path.path, &["std::hint::spin_loop", "core::hint::spin_loop"])))
}

fn result_variant(pattern: &syn::Pat) -> Option<&'static str> {
    let syn::Pat::TupleStruct(pattern) = pattern else {
        return None;
    };
    if pattern.qself.is_some()
        || !pattern.attrs.is_empty()
        || pattern.elems.len() != 1
        || !matches!(pattern.elems.first(), Some(syn::Pat::Wild(wild)) if wild.attrs.is_empty())
    {
        return None;
    }
    if path_matches(
        &pattern.path,
        &[
            "Ok",
            "Result::Ok",
            "std::result::Result::Ok",
            "core::result::Result::Ok",
        ],
    ) {
        Some("Ok")
    } else if path_matches(
        &pattern.path,
        &[
            "Err",
            "Result::Err",
            "std::result::Result::Err",
            "core::result::Result::Err",
        ],
    ) {
        Some("Err")
    } else {
        None
    }
}

fn retry_without_visible_bound(loop_: &ExprLoop) -> Option<usize> {
    let [syn::Stmt::Expr(Expr::Match(dispatch), _)] = loop_.body.stmts.as_slice() else {
        return None;
    };
    if !dispatch.attrs.is_empty() || dispatch.arms.len() != 2 {
        return None;
    }
    let mut success = false;
    let mut failure = false;
    for arm in &dispatch.arms {
        if !arm.attrs.is_empty() || conditional_expression(&arm.body) {
            return None;
        }
        match (result_variant(&arm.pat)?, strip_parens(&arm.body)) {
            ("Ok", Expr::Break(exit)) if exit.label.is_none() && exit.attrs.is_empty() => {
                success = true
            }
            ("Err", Expr::Continue(next)) if next.label.is_none() && next.attrs.is_empty() => {
                failure = true
            }
            _ => return None,
        }
    }
    (success && failure).then(|| loop_.span().start().line)
}

fn local_path_name(expression: &Expr) -> Option<&syn::Ident> {
    let Expr::Path(path) = strip_parens(expression) else {
        return None;
    };
    if path.qself.is_some() {
        return None;
    }
    path.path.get_ident()
}

// Recognize the adjacent fresh Vec / contains / push ordered-dedup shape.
// Do not infer unknown collection types, evaluate fixed array/range iterators,
// or treat arbitrary loop bodies as proof that membership work is redundant.
fn fresh_ordered_vec(statement: &syn::Stmt) -> Option<&syn::Ident> {
    if conditional_statement(statement) {
        return None;
    }
    let syn::Stmt::Local(local) = statement else {
        return None;
    };
    let syn::Pat::Ident(binding) = &local.pat else {
        return None;
    };
    if !local.attrs.is_empty()
        || !binding.attrs.is_empty()
        || binding.by_ref.is_some()
        || binding.subpat.is_some()
        || binding.mutability.is_none()
    {
        return None;
    }
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    let Expr::Call(call) = strip_parens(&init.expr) else {
        return None;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return None;
    };
    (call.args.is_empty()
        && path.qself.is_none()
        && call.attrs.is_empty()
        && path_matches(
            &path.path,
            &["Vec::new", "std::vec::Vec::new", "alloc::vec::Vec::new"],
        ))
    .then_some(&binding.ident)
}

fn ordered_push(statement: &syn::Stmt) -> Option<(&syn::Ident, &Expr)> {
    if conditional_statement(statement) {
        return None;
    }
    let syn::Stmt::Expr(Expr::MethodCall(call), _) = statement else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.method != "push"
        || call.turbofish.is_some()
        || call.args.len() != 1
    {
        return None;
    }
    Some((
        local_path_name(&call.receiver)?,
        strip_parens(&call.args[0]),
    ))
}

fn growing_vec_dedup(block: &syn::Block, index: usize) -> Option<usize> {
    let statement = block.stmts.get(index)?;
    let syn::Stmt::Expr(Expr::ForLoop(repeated), _) = statement else {
        return None;
    };
    if conditional_statement(statement) || repeated.label.is_some() {
        return None;
    }
    let item = plain_binding(&repeated.pat)?;
    // The real witnesses consume a local input or the result of a simple call.
    // In particular, fixed literal arrays, ranges and derived fallback chains
    // are not promoted.
    let source = strip_parens(&repeated.expr);
    if !(local_path_name(source).is_some_and(|name| {
        !name
            .to_string()
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch == '_' || ch.is_ascii_digit())
    }) || matches!(source, Expr::Call(call) if !call.args.is_empty()
            && matches!(strip_parens(&call.func), Expr::Path(path) if path.qself.is_none())))
    {
        return None;
    }
    let [guard] = repeated.body.stmts.as_slice() else {
        return None;
    };
    if conditional_statement(guard) {
        return None;
    }
    let syn::Stmt::Expr(Expr::If(guard), _) = guard else {
        return None;
    };
    if !guard.attrs.is_empty() || guard.else_branch.is_some() {
        return None;
    }
    let Expr::Unary(negated) = strip_parens(&guard.cond) else {
        return None;
    };
    if !matches!(negated.op, UnOp::Not(_)) || !negated.attrs.is_empty() {
        return None;
    }
    let Expr::MethodCall(contains) = strip_parens(&negated.expr) else {
        return None;
    };
    if !contains.attrs.is_empty()
        || contains.method != "contains"
        || contains.turbofish.is_some()
        || contains.args.len() != 1
    {
        return None;
    }
    let seen = local_path_name(&contains.receiver)?;
    if item == seen {
        return None;
    }
    let Expr::Reference(reference) = strip_parens(&contains.args[0]) else {
        return None;
    };
    if reference.mutability.is_some() || local_path_name(&reference.expr) != Some(item) {
        return None;
    }
    let prior = block.stmts.get(index.checked_sub(1)?)?;
    let prior_vec = fresh_ordered_vec(prior)?;
    match guard.then_branch.stmts.as_slice() {
        [only] => {
            let (output, value) = ordered_push(only)?;
            if output != seen || prior_vec != seen || local_path_name(value) != Some(item) {
                return None;
            }
        }
        [first, second] => {
            // Core's generic dedup maintains a second vector, cloning into the
            // growing membership vector while moving the original to output.
            let (membership, value) = ordered_push(first)?;
            let (output, original) = ordered_push(second)?;
            let Expr::MethodCall(clone) = value else {
                return None;
            };
            let other_vec = fresh_ordered_vec(block.stmts.get(index.checked_sub(2)?)?)?;
            if membership != seen
                || output == seen
                || output == item
                || other_vec == prior_vec
                || ![prior_vec, other_vec].contains(&seen)
                || ![prior_vec, other_vec].contains(&output)
                || clone.method != "clone"
                || !clone.args.is_empty()
                || clone.turbofish.is_some()
                || !clone.attrs.is_empty()
                || local_path_name(&clone.receiver) != Some(item)
                || local_path_name(original) != Some(item)
            {
                return None;
            }
        }
        _ => return None,
    }
    Some(contains.span().start().line)
}

fn sort_statement(statement: &syn::Stmt) -> Option<&ExprMethodCall> {
    let syn::Stmt::Expr(Expr::MethodCall(call), Some(_)) = statement else {
        return None;
    };
    (call.attrs.is_empty()
        && call.args.is_empty()
        && call.turbofish.is_none()
        && matches!(call.method.to_string().as_str(), "sort" | "sort_unstable"))
    .then_some(call)
}

fn sort_for_extremum(block: &syn::Block) -> Option<usize> {
    let [
        ..,
        syn::Stmt::Local(local),
        sort,
        syn::Stmt::Expr(Expr::MethodCall(endpoint), None),
    ] = block.stmts.as_slice()
    else {
        return None;
    };
    if !local.attrs.is_empty() || local.init.is_none() || !endpoint.attrs.is_empty() {
        return None;
    }
    let syn::Pat::Type(typed) = &local.pat else {
        return None;
    };
    if known_type(&typed.ty) != Some("Vec") {
        return None;
    }
    let syn::Pat::Ident(binding) = typed.pat.as_ref() else {
        return None;
    };
    if binding.mutability.is_none() || binding.by_ref.is_some() || binding.subpat.is_some() {
        return None;
    }
    let sort = sort_statement(sort)?;
    if local_path_name(&sort.receiver) != Some(&binding.ident)
        || !endpoint.args.is_empty()
        || endpoint.turbofish.is_some()
        || !matches!(endpoint.method.to_string().as_str(), "next" | "next_back")
    {
        return None;
    }
    let Expr::MethodCall(iter) = strip_parens(&endpoint.receiver) else {
        return None;
    };
    (iter.method == "into_iter"
        && iter.args.is_empty()
        && iter.turbofish.is_none()
        && local_path_name(&iter.receiver) == Some(&binding.ident))
    .then(|| sort.span().start().line)
}

fn is_literal_delimiter_split(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::MethodCall(split)
        if split.method == "split"
            && split.attrs.is_empty()
            && split.turbofish.is_none()
            && split.args.len() == 1
            && matches!(split.args.first(), Some(Expr::Lit(literal))
                if literal.attrs.is_empty()
                    && (matches!(literal.lit, Lit::Char(_))
                        || matches!(&literal.lit, Lit::Str(value) if !value.value().is_empty()))))
}

fn split_vec_before_fixed_arity(pair: &[syn::Stmt]) -> Option<usize> {
    let [syn::Stmt::Local(local), next] = pair else {
        return None;
    };
    let init = local.init.as_ref()?;
    let Expr::MethodCall(collect) = strip_parens(&init.expr) else {
        return None;
    };
    let (binding, annotated_vec) = match &local.pat {
        syn::Pat::Type(typed) if typed.attrs.is_empty() => (
            plain_binding(&typed.pat)?,
            known_type(&typed.ty) == Some("Vec"),
        ),
        pat => (plain_binding(pat)?, false),
    };
    if init.diverge.is_some()
        || !local.attrs.is_empty()
        || !collect.attrs.is_empty()
        || collect.method != "collect"
        || !collect.args.is_empty()
        || !(is_explicit_vec_collect(collect) || (annotated_vec && collect.turbofish.is_none()))
    {
        return None;
    }
    if !is_literal_delimiter_split(&collect.receiver) {
        return None;
    }
    let next_expr = match next {
        syn::Stmt::Expr(expr, _) => expr,
        syn::Stmt::Local(next_local) => {
            let init = next_local.init.as_ref()?;
            if !next_local.attrs.is_empty() || init.diverge.is_some() {
                return None;
            }
            &init.expr
        }
        _ => return None,
    };
    let (condition, when_true) = match strip_parens(next_expr) {
        Expr::If(guard) if guard.attrs.is_empty() => (&*guard.cond, Some(&guard.then_branch)),
        condition => (condition, None),
    };
    if !leading_split_arity_check(condition, binding) {
        return None;
    }

    // Length-only consumers stay with Clippy. Look for an independent read
    // of the parts, and do not infer identity through a shadow or nested item.
    let mut read = SplitPartsRead {
        binding,
        read: false,
        shadow: false,
        remaining: 128,
        incomplete: false,
    };
    read.visit_expr(condition);
    if let Some(block) = when_true {
        read.visit_block(block);
    }
    (read.read && !read.shadow && !read.incomplete).then(|| collect.method.span().start().line)
}

fn leading_split_arity_check(mut expr: &Expr, binding: &syn::Ident) -> bool {
    for _ in 0..16 {
        let Expr::Binary(binary) = strip_parens(expr) else {
            return false;
        };
        if !binary.attrs.is_empty() {
            return false;
        }
        match binary.op {
            BinOp::And(_) => expr = &binary.left,
            BinOp::Or(_) => {
                return small_split_arity_equality(&binary.left, binding)
                    && small_split_arity_equality(&binary.right, binding);
            }
            _ => return small_split_arity_equality(expr, binding),
        }
    }
    false
}

fn small_split_arity_equality(expr: &Expr, binding: &syn::Ident) -> bool {
    let Expr::Binary(binary) = strip_parens(expr) else {
        return false;
    };
    fn matches_count(expr: &Expr, count: &Expr, binding: &syn::Ident) -> bool {
        matches!(strip_parens(expr), Expr::MethodCall(len)
            if len.method == "len" && len.attrs.is_empty() && len.turbofish.is_none()
                && len.args.is_empty() && local_path_name(&len.receiver) == Some(binding))
            && unsigned_literal(count).is_some_and(|(count, suffix)| {
                (1..=16).contains(&count) && matches!(suffix, "" | "usize")
            })
    }
    binary.attrs.is_empty()
        && matches!(binary.op, BinOp::Eq(_))
        && (matches_count(&binary.left, &binary.right, binding)
            || matches_count(&binary.right, &binary.left, binding))
}

struct SplitPartsRead<'a> {
    binding: &'a syn::Ident,
    read: bool,
    shadow: bool,
    remaining: usize,
    incomplete: bool,
}

impl<'ast> Visit<'ast> for SplitPartsRead<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            self.incomplete = true;
            return;
        };
        self.remaining = remaining;
        visit::visit_expr(self, expr);
    }

    fn visit_expr_index(&mut self, expr: &'ast syn::ExprIndex) {
        self.read |= expr.attrs.is_empty() && local_path_name(&expr.expr) == Some(self.binding);
        visit::visit_expr_index(self, expr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        self.read |= call.method == "iter"
            && call.attrs.is_empty()
            && call.args.is_empty()
            && call.turbofish.is_none()
            && local_path_name(&call.receiver) == Some(self.binding);
        visit::visit_expr_method_call(self, call);
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.shadow |= pat.ident == *self.binding;
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn direct_iter(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::MethodCall(call)
        if call.method == "iter" && call.args.is_empty() && call.turbofish.is_none())
}

// Deliberately match only the leading if-let and its leading initializer.
// An arbitrary statement, callback or row-dependent receiver is not evidence
// of invariant normalization.
fn repeated_filter_normalization(filter: &ExprMethodCall) -> Option<usize> {
    let Expr::MethodCall(iter) = filter.receiver.as_ref() else {
        return None;
    };
    let Expr::Closure(closure) = filter.args.first().filter(|_| filter.args.len() == 1)? else {
        return None;
    };
    if !filter.attrs.is_empty()
        || filter.turbofish.is_some()
        || !iter.attrs.is_empty()
        || !direct_iter(&filter.receiver)
        || local_path_name(&iter.receiver).is_none()
        || !closure.attrs.is_empty()
        || closure.asyncness.is_some()
    {
        return None;
    }
    let row = closure
        .inputs
        .first()
        .filter(|_| closure.inputs.len() == 1)?;
    let row = plain_binding(row)?;
    let Expr::Block(body) = closure.body.as_ref() else {
        return None;
    };
    let syn::Stmt::Expr(Expr::If(guard), _) = body.block.stmts.first()? else {
        return None;
    };
    let Expr::Let(condition) = guard.cond.as_ref() else {
        return None;
    };
    let syn::Pat::TupleStruct(some) = condition.pat.as_ref() else {
        return None;
    };
    let source = local_path_name(&condition.expr)?;
    if source == row
        || !body.attrs.is_empty()
        || body.label.is_some()
        || !guard.attrs.is_empty()
        || !condition.attrs.is_empty()
        || !some.attrs.is_empty()
        || !some.path.is_ident("Some")
        || some.elems.len() != 1
    {
        return None;
    }
    let binding = plain_binding(some.elems.first()?)?;
    let syn::Stmt::Local(local) = guard.then_branch.stmts.first()? else {
        return None;
    };
    let init = local.init.as_ref()?;
    if !local.attrs.is_empty() || init.diverge.is_some() || plain_binding(&local.pat).is_none() {
        return None;
    }
    let Expr::MethodCall(lower) = init.expr.as_ref() else {
        return None;
    };
    let Expr::MethodCall(trim) = lower.receiver.as_ref() else {
        return None;
    };
    ((lower.method == "to_lowercase" || lower.method == "to_ascii_lowercase")
        && trim.method == "trim"
        && [lower, trim]
            .iter()
            .all(|call| call.attrs.is_empty() && call.args.is_empty() && call.turbofish.is_none())
        && local_path_name(&trim.receiver) == Some(binding))
    .then(|| lower.method.span().start().line)
}

fn iterator_count(expression: &Expr) -> bool {
    let Expr::MethodCall(count) = strip_parens(expression) else {
        return false;
    };
    if count.method != "count" || !count.args.is_empty() || count.turbofish.is_some() {
        return false;
    }
    direct_iter(&count.receiver)
        || matches!(strip_parens(&count.receiver), Expr::MethodCall(filter)
            if filter.method == "filter" && filter.args.len() == 1
                && filter.turbofish.is_none() && direct_iter(&filter.receiver))
}

fn full_char_count_over_limit(count: &Expr, limit: &Expr) -> bool {
    let full_count = matches!(strip_parens(count), Expr::MethodCall(count)
        if count.attrs.is_empty()
            && count.method == "count"
            && count.args.is_empty()
            && count.turbofish.is_none()
            && !conditional_expression(&count.receiver)
            && matches!(strip_parens(&count.receiver), Expr::MethodCall(chars)
                if chars.attrs.is_empty()
                    && chars.method == "chars"
                    && chars.args.is_empty()
                    && chars.turbofish.is_none()));
    if !full_count || conditional_expression(count) || conditional_expression(limit) {
        return false;
    }

    // Reading a named bound does not require changing the source's scalar
    // counting units. Leave computed bounds to review.
    unsigned_literal(limit)
        .is_some_and(|(value, suffix)| value > 0 && matches!(suffix, "" | "usize"))
        || matches!(strip_parens(limit), Expr::Path(path)
        if path.attrs.is_empty() && path.qself.is_none() && path.path.leading_colon.is_none()
            && (path.path.get_ident().is_some()
                || path.path.segments.first().is_some_and(|root| {
                    root.ident == "crate" || root.ident == "self" || root.ident == "super"
                }) && path.path.segments.iter().all(|segment| segment.arguments.is_empty())))
}

// Only the leading local initializer can establish the parameter's identity
// without a general binding pass. The explicit standard Option/reference
// shape and qualified JSON Value bound the predicate to a known API shape.
fn json_option_clone_before_shape_filter(
    signature: &Signature,
    block: &syn::Block,
) -> Option<usize> {
    let syn::Stmt::Local(local) = block.stmts.first()? else {
        return None;
    };
    if !local.attrs.is_empty() {
        return None;
    }
    let mut expression = strip_parens(&local.init.as_ref()?.expr);
    if let Expr::MethodCall(fallback) = expression
        && fallback.method == "unwrap_or_else"
        && fallback.attrs.is_empty()
        && fallback.turbofish.is_none()
        && fallback.args.len() == 1
    {
        expression = strip_parens(&fallback.receiver);
    }
    let Expr::MethodCall(filter) = expression else {
        return None;
    };
    if filter.method != "filter"
        || !filter.attrs.is_empty()
        || filter.turbofish.is_some()
        || filter.args.len() != 1
        || conditional_expression(&local.init.as_ref()?.expr)
    {
        return None;
    }
    let Expr::MethodCall(clone) = strip_parens(&filter.receiver) else {
        return None;
    };
    if clone.method != "cloned"
        || !clone.attrs.is_empty()
        || clone.turbofish.is_some()
        || !clone.args.is_empty()
    {
        return None;
    }
    let parameter = local_path_name(&clone.receiver)?;
    if !signature.inputs.iter().any(|argument| {
        let FnArg::Typed(argument) = argument else {
            return false;
        };
        if !argument.attrs.is_empty() || plain_binding(&argument.pat) != Some(parameter) {
            return false;
        }
        let Type::Path(option) = argument.ty.as_ref() else {
            return false;
        };
        if option.qself.is_some()
            || !path_matches(
                &option.path,
                &["Option", "std::option::Option", "core::option::Option"],
            )
        {
            return false;
        }
        let Some(Type::Reference(reference)) = option
            .path
            .segments
            .last()
            .and_then(|segment| first_type_argument(&segment.arguments))
        else {
            return false;
        };
        reference.mutability.is_none()
            && matches!(reference.elem.as_ref(), Type::Path(value)
                if value.qself.is_none() && path_matches(&value.path, &["serde_json::Value"]))
    }) {
        return None;
    }
    let Expr::Closure(predicate) = filter.args.first()? else {
        return None;
    };
    if !predicate.attrs.is_empty()
        || predicate.asyncness.is_some()
        || predicate.constness.is_some()
        || predicate.lifetimes.is_some()
        || !matches!(predicate.output, ReturnType::Default)
        || predicate.inputs.len() != 1
        || predicate.capture.is_some()
    {
        return None;
    }
    let binding = plain_binding(predicate.inputs.first()?)?;
    let Expr::MethodCall(kind) = strip_parens(&predicate.body) else {
        return None;
    };
    // A null-only rejection is cheap to clone, so do not report it.
    (matches!(
        kind.method.to_string().as_str(),
        "is_object" | "is_array" | "is_string"
    ) && kind.attrs.is_empty()
        && kind.turbofish.is_none()
        && kind.args.is_empty()
        && local_path_name(&kind.receiver) == Some(binding))
    .then(|| clone.method.span().start().line)
}

fn json_clone_for_status(status: &ExprMethodCall) -> Option<usize> {
    if !status.attrs.is_empty() || !status.args.is_empty() || status.turbofish.is_some() {
        return None;
    }
    json_clone_decode(&status.receiver)
}

fn json_clone_decode(expression: &Expr) -> Option<usize> {
    if !single_argument_call(expression, &["serde_json::from_value"]) {
        return None;
    }
    let Expr::Call(decode) = strip_parens(expression) else {
        return None;
    };
    let argument = decode.args.first()?;
    let Expr::MethodCall(clone) = strip_parens(argument) else {
        return None;
    };
    if conditional_expression(argument)
        || !clone.attrs.is_empty()
        || clone.method != "clone"
        || !clone.args.is_empty()
        || clone.turbofish.is_some()
    {
        return None;
    }
    let source = strip_parens(&clone.receiver);
    (local_path_name(source).is_some()
        || matches!(source, Expr::Unary(deref)
            if deref.attrs.is_empty() && matches!(deref.op, UnOp::Deref(_))
                && local_path_name(&deref.expr).is_some())
        || matches!(source, Expr::Field(field)
            if field.attrs.is_empty() && local_path_name(&field.base).is_some()))
    .then(|| clone.method.span().start().line)
}

fn json_round_trip(path: &Path, argument: &Expr) -> bool {
    if path_matches(path, &["serde_json::from_value"]) {
        return matches!(strip_parens(argument), Expr::Try(tried)
            if single_argument_call(&tried.expr, &["serde_json::to_value"]));
    }
    let serializer = if path_matches(path, &["serde_json::from_str"]) {
        "serde_json::to_string"
    } else if path_matches(path, &["serde_json::from_slice"]) {
        "serde_json::to_vec"
    } else {
        return false;
    };
    matches!(strip_parens(argument), Expr::Reference(reference)
        if reference.mutability.is_none() && matches!(strip_parens(&reference.expr), Expr::Try(tried)
            if single_argument_call(&tried.expr, &[serializer])))
}

fn format_rebuilds_prefix(left: &Expr, right: &Expr) -> bool {
    let Some(name) = local_path_name(left) else {
        return false;
    };
    let Expr::Macro(format) = strip_parens(right) else {
        return false;
    };
    if !path_matches(
        &format.mac.path,
        &["format", "std::format", "alloc::format"],
    ) {
        return false;
    }
    let Ok(args) = format
        .mac
        .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
    else {
        return false;
    };
    args.len() == 3
        && matches!(args.first(), Some(Expr::Lit(literal))
            if matches!(&literal.lit, Lit::Str(pattern) if pattern.value() == "{}{}"))
        && args.iter().nth(1).and_then(local_path_name) == Some(name)
}

// Literal-only numeric checks intentionally avoid inferred types and target-dependent widths.
fn unsigned_literal(expression: &Expr) -> Option<(u128, &str)> {
    if conditional_expression(expression) {
        return None;
    }
    let Expr::Lit(literal) = strip_parens(expression) else {
        return None;
    };
    if !literal.attrs.is_empty() {
        return None;
    }
    let Lit::Int(number) = &literal.lit else {
        return None;
    };
    let suffix = number.suffix();
    // Suffix-only float literals such as `100f32` can arrive as LitInt.
    if suffix.starts_with('f') {
        return None;
    }
    Some((number.base10_parse().ok()?, suffix))
}

fn unsigned_max(primitive: &str) -> Option<u128> {
    match primitive {
        "u8" => Some(u128::from(u8::MAX)),
        "u16" => Some(u128::from(u16::MAX)),
        "u32" => Some(u128::from(u32::MAX)),
        "u64" => Some(u128::from(u64::MAX)),
        "u128" => Some(u128::MAX),
        _ => None,
    }
}

fn explicit_unsigned_pair<'a>(
    left: &'a Expr,
    right: &'a Expr,
) -> Option<(u128, u128, &'a str, u128)> {
    let (left, left_type) = unsigned_literal(left)?;
    let (right, right_type) = unsigned_literal(right)?;
    let primitive = match (left_type, right_type) {
        ("", right) => right,
        (left, "") => left,
        (left, right) if left == right => left,
        _ => return None,
    };
    let max = unsigned_max(primitive)?;
    (left <= max && right <= max).then_some((left, right, primitive, max))
}

fn overflowing_literal_policy(call: &ExprMethodCall) -> Option<(&str, &'static str)> {
    // Unlike binary operators, method resolution needs a known receiver type.
    if unsigned_literal(&call.receiver)?.1.is_empty() {
        return None;
    }
    let (left, right, primitive, max) = explicit_unsigned_pair(&call.receiver, call.args.first()?)?;
    let name = call.method.to_string();
    let (operation, policy) = if let Some(operation) = name.strip_prefix("wrapping_") {
        (operation, "wrapping")
    } else {
        (name.strip_prefix("saturating_")?, "saturating")
    };
    let result = match operation {
        "add" => left.checked_add(right),
        "sub" => left.checked_sub(right),
        "mul" => left.checked_mul(right),
        _ => return None,
    };
    (result.is_none_or(|value| value > max)).then_some((primitive, policy))
}

fn float_cast_target(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.qself.is_none()
        && path_matches(&path.path, &["f32", "f64", "std::primitive::f32", "std::primitive::f64",
            "core::primitive::f32", "core::primitive::f64"]))
}

fn literal_integer_fraction(left: &Expr, right: &Expr) -> bool {
    explicit_unsigned_pair(left, right)
        .is_some_and(|(left, right, _, _)| right != 0 && left % right != 0)
}

fn explicit_nan(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Path(path) if path.qself.is_none()
    && path_matches(&path.path, &[
        "f32::NAN", "f64::NAN", "std::f32::NAN", "std::f64::NAN", "core::f32::NAN", "core::f64::NAN",
        "std::primitive::f32::NAN", "std::primitive::f64::NAN", "core::primitive::f32::NAN", "core::primitive::f64::NAN",
    ]))
}

fn reversed_literal_range(expression: &Expr) -> bool {
    if conditional_expression(expression) {
        return false;
    }
    let Expr::Range(range) = strip_parens(expression) else {
        return false;
    };
    let Some((start, end)) = range.start.as_deref().zip(range.end.as_deref()) else {
        return false;
    };
    if let Some((left, right, _, _)) = explicit_unsigned_pair(start, end) {
        return left > right;
    }
    matches!((unsigned_literal(start), unsigned_literal(end)),
        (Some((left, "")), Some((right, ""))) if left > right && left <= i32::MAX as u128)
}

fn duration_unit(path: &Path, constructor: bool) -> Option<&'static str> {
    let last = path.segments.last()?.ident.to_string();
    let qualified = format!("std::time::Duration::{last}");
    let core = format!("core::time::Duration::{last}");
    if !path_matches(path, &[qualified.as_str(), core.as_str()]) {
        return None;
    }
    match (constructor, last.as_str()) {
        (true, "from_secs") | (false, "as_secs") => Some("seconds"),
        (true, "from_millis") | (false, "as_millis") => Some("milliseconds"),
        (true, "from_micros") | (false, "as_micros") => Some("microseconds"),
        (true, "from_nanos") | (false, "as_nanos") => Some("nanoseconds"),
        _ => None,
    }
}

fn mismatched_duration_units(path: &Path, argument: &Expr) -> Option<(&'static str, &'static str)> {
    let output = duration_unit(path, true)?;
    let argument = match strip_parens(argument) {
        Expr::Cast(cast)
            if matches!(cast.ty.as_ref(), Type::Path(ty)
            if ty.qself.is_none() && ty.path.is_ident("u64")) =>
        {
            strip_parens(&cast.expr)
        }
        expression => expression,
    };
    let Expr::Call(call) = argument else {
        return None;
    };
    let Expr::Path(accessor) = call.func.as_ref() else {
        return None;
    };
    if accessor.qself.is_some() || call.args.len() != 1 {
        return None;
    }
    let input = duration_unit(&accessor.path, false)?;
    (input != output).then_some((input, output))
}

fn explicit_size_of(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Call(call) if call.args.is_empty()
        && matches!(call.func.as_ref(), Expr::Path(function) if function.qself.is_none()
            && path_matches(&function.path, &["std::mem::size_of", "core::mem::size_of"])))
}

fn unchecked_size_product(expression: &Expr) -> bool {
    let Expr::Binary(product) = strip_parens(expression) else {
        return false;
    };
    matches!(&product.op, BinOp::Mul(_))
        && ((explicit_size_of(&product.left) && local_path_name(&product.right).is_some())
            || (local_path_name(&product.left).is_some() && explicit_size_of(&product.right)))
}

fn string_literal(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Lit(literal)
        if matches!(&literal.lit, Lit::Str(_)))
}

fn direct_file_open(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Try(tried)
        if single_argument_call(&tried.expr, &["std::fs::File::open"]))
}

fn unwrapped_reader(expression: &Expr) -> &Expr {
    match strip_parens(expression) {
        Expr::Reference(reference) if reference.mutability.is_some() => {
            strip_parens(&reference.expr)
        }
        expression => expression,
    }
}

fn direct_sync_reader(expression: &Expr) -> bool {
    let Expr::Try(tried) = unwrapped_reader(expression) else {
        return false;
    };
    single_argument_call(
        &tried.expr,
        &["std::fs::File::open", "std::net::TcpStream::connect"],
    )
}

fn direct_async_reader(expression: &Expr) -> bool {
    let Expr::Try(tried) = unwrapped_reader(expression) else {
        return false;
    };
    matches!(strip_parens(&tried.expr), Expr::Await(awaited)
        if single_argument_call(&awaited.base, &["tokio::fs::File::open", "tokio::net::TcpStream::connect"]))
}

fn literal_get_binding(statement: &syn::Stmt) -> Option<(&syn::Ident, String, usize)> {
    let syn::Stmt::Local(local) = statement else {
        return None;
    };
    if !local.attrs.is_empty() {
        return None;
    }
    let binding = plain_binding(&local.pat)?;
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    let expression = strip_parens(&init.expr);
    if !direct_reqwest_response(expression) {
        return None;
    }
    let Expr::Try(tried) = expression else {
        return None;
    };
    let Expr::Await(awaited) = strip_parens(&tried.expr) else {
        return None;
    };
    let Expr::Call(call) = strip_parens(&awaited.base) else {
        return None;
    };
    let Expr::Lit(literal) = strip_parens(call.args.first()?) else {
        return None;
    };
    let Lit::Str(url) = &literal.lit else {
        return None;
    };
    Some((binding, url.value(), call.span().start().line))
}

fn direct_reqwest_response(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::Try(tried)
        if matches!(strip_parens(&tried.expr), Expr::Await(awaited)
            if single_argument_call(&awaited.base, &["reqwest::get"])))
}

// Restrict constant-only reviews to literals or an explicit unit; do not
// treat arbitrary expressions, calls, macros, or paths as pure.
fn constant_tail(block: &syn::Block) -> Option<String> {
    let [syn::Stmt::Expr(expression, None)] = block.stmts.as_slice() else {
        return None;
    };
    match strip_parens(expression) {
        Expr::Lit(literal) if literal.attrs.is_empty() => match &literal.lit {
            Lit::Bool(value) => Some(value.value.to_string()),
            Lit::Int(value) => Some(value.to_string()),
            Lit::Float(value) => Some(value.to_string()),
            Lit::Str(value) => Some(format!("str:{:?}", value.value())),
            Lit::Byte(value) => Some(format!("byte:{}", value.value())),
            Lit::Char(value) => Some(format!("char:{:?}", value.value())),
            _ => None,
        },
        Expr::Tuple(tuple) if tuple.attrs.is_empty() && tuple.elems.is_empty() => {
            Some("()".to_owned())
        }
        _ => None,
    }
}

fn identical_constant_branches(expression: &ExprIf) -> bool {
    let Some((_, otherwise)) = &expression.else_branch else {
        return false;
    };
    let Expr::Block(otherwise) = otherwise.as_ref() else {
        return false;
    };
    if !expression.attrs.is_empty()
        || !otherwise.attrs.is_empty()
        || otherwise.label.is_some()
        || matches!(strip_parens(&expression.cond), Expr::Let(_))
    {
        return false;
    }
    constant_tail(&expression.then_branch)
        .zip(constant_tail(&otherwise.block))
        .is_some_and(|(left, right)| left == right)
}

fn unit_result_type(output: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Path(ty) = ty.as_ref() else {
        return false;
    };
    if ty.qself.is_some()
        || !path_matches(
            &ty.path,
            &["Result", "std::result::Result", "core::result::Result"],
        )
    {
        return false;
    }
    let Some(last) = ty.path.segments.last() else {
        return false;
    };
    let PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return false;
    };
    arguments.args.len() == 2
        && matches!(arguments.args.first(), Some(GenericArgument::Type(Type::Tuple(tuple))) if tuple.elems.is_empty())
        && matches!(arguments.args.iter().nth(1), Some(GenericArgument::Type(_)))
}

fn explicitly_ignored_inputs(signature: &Signature) -> bool {
    let mut has_input = false;
    for input in &signature.inputs {
        let FnArg::Typed(argument) = input else {
            continue;
        };
        has_input = true;
        if !argument.attrs.is_empty()
            || !(matches!(&*argument.pat, syn::Pat::Wild(_))
                || plain_binding(&argument.pat)
                    .is_some_and(|binding| binding.to_string().starts_with('_')))
        {
            return false;
        }
    }
    has_input
}

fn unit_success_tail(block: &syn::Block) -> bool {
    let [syn::Stmt::Expr(Expr::Call(call), None)] = block.stmts.as_slice() else {
        return false;
    };
    call.attrs.is_empty()
        && call.args.len() == 1
        && matches!(call.args.first(), Some(Expr::Tuple(tuple)) if tuple.attrs.is_empty() && tuple.elems.is_empty())
        && matches!(call.func.as_ref(), Expr::Path(path) if path.qself.is_none()
            && path_matches(&path.path, &["Ok", "Result::Ok", "std::result::Result::Ok", "core::result::Result::Ok"]))
}

fn ignored_argument_success(signature: &Signature, block: &syn::Block) -> bool {
    unit_result_type(&signature.output)
        && explicitly_ignored_inputs(signature)
        && unit_success_tail(block)
}

pub(in crate::hygiene) fn predicate_method_name(name: &str) -> bool {
    matches!(
        name,
        "validate" | "is_valid" | "authorize" | "is_authorized" | "can_access" | "has_permission"
    ) || [
        "validate_",
        "is_valid_",
        "authorize_",
        "is_authorized_",
        "has_permission_",
        "can_access_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn lookup_method_name(name: &str) -> bool {
    matches!(
        name,
        "find" | "lookup" | "search" | "load" | "fetch" | "list"
    ) || ["find_", "lookup_", "search_", "load_", "fetch_", "list_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn operation_method_name(name: &str) -> bool {
    matches!(
        name,
        "save"
            | "write"
            | "insert"
            | "update"
            | "delete"
            | "remove"
            | "persist"
            | "validate"
            | "authorize"
    ) || [
        "save_",
        "write_",
        "insert_",
        "update_",
        "delete_",
        "remove_",
        "persist_",
        "validate_",
        "authorize_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn boolean_return(output: &ReturnType) -> bool {
    matches!(output, ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::Path(path)
        if path.qself.is_none() && path_matches(&path.path, &["bool", "std::primitive::bool", "core::primitive::bool"])))
}

fn constant_boolean_tail(block: &syn::Block) -> bool {
    matches!(block.stmts.as_slice(), [syn::Stmt::Expr(expression, None)]
        if matches!(strip_parens(expression), Expr::Lit(literal)
            if literal.attrs.is_empty() && matches!(&literal.lit, Lit::Bool(_))))
}

fn empty_lookup_tail(output: &ReturnType, block: &syn::Block) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let [syn::Stmt::Expr(expression, None)] = block.stmts.as_slice() else {
        return false;
    };
    let expression = strip_parens(expression);
    if matches!(ty.as_ref(), Type::Path(path) if path.qself.is_none()
        && path_matches(&path.path, &["Option", "std::option::Option", "core::option::Option"]))
    {
        return matches!(expression, Expr::Path(path) if path.qself.is_none() && path.attrs.is_empty()
            && path_matches(&path.path, &["None", "Option::None", "std::option::Option::None", "core::option::Option::None"]));
    }
    known_type(ty) == Some("Vec")
        && match expression {
            Expr::Call(call) if call.attrs.is_empty() && call.args.is_empty() => {
                matches!(call.func.as_ref(), Expr::Path(path) if path.qself.is_none()
                    && path_matches(&path.path, &["Vec::new", "std::vec::Vec::new", "alloc::vec::Vec::new"]))
            }
            Expr::Macro(mac) => {
                mac.attrs.is_empty()
                    && mac.mac.tokens.is_empty()
                    && path_matches(&mac.mac.path, &["vec", "std::vec", "alloc::vec"])
            }
            _ => false,
        }
}

fn direct_forwarding_function(signature: &Signature, block: &syn::Block) -> bool {
    if signature.asyncness.is_some()
        || signature.constness.is_some()
        || !matches!(signature.safety, syn::Safety::Default)
        || signature.abi.is_some()
        || signature.variadic.is_some()
        || signature.inputs.is_empty()
        || !signature.generics.params.is_empty()
        || signature.generics.where_clause.is_some()
    {
        return false;
    }
    let [syn::Stmt::Expr(Expr::Call(call), None)] = block.stmts.as_slice() else {
        return false;
    };
    let Expr::Path(callee) = call.func.as_ref() else {
        return false;
    };
    if !call.attrs.is_empty()
        || callee.qself.is_some()
        || callee.path.segments.len() < 2
        || call.args.len() != signature.inputs.len()
        || callee
            .path
            .segments
            .iter()
            .any(|segment| !matches!(&segment.arguments, PathArguments::None))
    {
        return false;
    }
    signature
        .inputs
        .iter()
        .zip(&call.args)
        .all(|(input, value)| {
            matches!(input, FnArg::Typed(argument) if argument.attrs.is_empty()
            && plain_binding(&argument.pat).is_some()
            && plain_binding(&argument.pat) == local_path_name(value))
        })
}

fn scalar_inspection(call: &ExprMethodCall) -> bool {
    call.args.is_empty()
        && call.turbofish.is_none()
        && matches!(call.method.to_string().as_str(), "len" | "is_empty")
}

fn tail_inspection(block: &syn::Block) -> Option<&ExprMethodCall> {
    let [syn::Stmt::Expr(expression, None)] = block.stmts.as_slice() else {
        return None;
    };
    let Expr::MethodCall(call) = strip_parens(expression) else {
        return None;
    };
    scalar_inspection(call).then_some(call)
}

fn publication_receiver(expr: &Expr) -> bool {
    let name = match strip_parens(expr) {
        Expr::Field(field)
            if field.attrs.is_empty()
                && local_path_name(&field.base).is_some_and(|name| name == "self") =>
        {
            match &field.member {
                Member::Named(name) => Some(name),
                Member::Unnamed(_) => None,
            }
        }
        _ => local_path_name(expr),
    };
    name.is_some_and(|name| name == "event_bus" || name == "event_publisher")
}

fn transaction_type(ty: &Type) -> bool {
    match ty {
        Type::Reference(reference) => transaction_type(&reference.elem),
        Type::Path(path) if path.qself.is_none() => path_matches(
            &path.path,
            &[
                "DatabaseTransaction",
                "sea_orm::DatabaseTransaction",
                "sea_orm::database::DatabaseTransaction",
            ],
        ),
        _ => false,
    }
}

fn tokio_mutex_type(ty: &Type) -> bool {
    let ty = match ty {
        Type::Reference(reference) => reference.elem.as_ref(),
        _ => ty,
    };
    matches!(ty, Type::Path(path) if path.qself.is_none()
        && path_matches(&path.path, &["tokio::sync::Mutex"]))
}

fn borrowed_str(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none()
        && matches!(reference.elem.as_ref(), Type::Path(path)
            if path.qself.is_none() && path.path.is_ident("str")))
}

fn stringifying_error(expr: &Expr) -> bool {
    let Expr::Closure(closure) = strip_parens(expr) else {
        return false;
    };
    if closure.inputs.len() != 1 || closure.asyncness.is_some() {
        return false;
    }
    let Some(binding) = closure.inputs.first().and_then(plain_binding) else {
        return false;
    };
    let Expr::MethodCall(call) = strip_parens(&closure.body) else {
        return false;
    };
    call.method == "to_string"
        && call.args.is_empty()
        && call.turbofish.is_none()
        && matches!(strip_parens(&call.receiver), Expr::Path(path)
            if path.qself.is_none() && path.path.is_ident(binding))
}

pub(super) fn path_matches(path: &Path, candidates: &[&str]) -> bool {
    candidates.iter().any(|candidate| {
        let mut expected = candidate.split("::");
        path.segments
            .iter()
            .all(|segment| expected.next().is_some_and(|name| segment.ident == name))
            && expected.next().is_none()
    })
}

fn is_tokio_spawn(call: &ExprCall) -> bool {
    matches!(call.func.as_ref(), Expr::Path(path)
        if path.qself.is_none() && call.args.len() == 1
            && path_matches(&path.path, &["tokio::spawn", "tokio::task::spawn"]))
}

fn is_executor_block_on(path: &Path) -> bool {
    path_matches(
        path,
        &[
            "futures::executor::block_on",
            "futures_executor::block_on",
            "pollster::block_on",
            "async_std::task::block_on",
            "tokio::runtime::Runtime::block_on",
            "tokio::runtime::Handle::block_on",
        ],
    )
}

fn fresh_buffer(expr: &Expr) -> Option<&'static str> {
    let Expr::Call(call) = strip_parens(expr) else {
        return None;
    };
    let Expr::Path(function) = call.func.as_ref() else {
        return None;
    };
    if function.qself.is_some() || call.args.len() != 1 || literal_length(call.args.first()?)? == 0
    {
        return None;
    }
    if path_matches(
        &function.path,
        &[
            "Vec::with_capacity",
            "std::vec::Vec::with_capacity",
            "alloc::vec::Vec::with_capacity",
        ],
    ) {
        Some("Vec")
    } else if path_matches(
        &function.path,
        &[
            "String::with_capacity",
            "std::string::String::with_capacity",
            "alloc::string::String::with_capacity",
        ],
    ) {
        Some("String")
    } else {
        None
    }
}

fn known_vec_growth(pair: &[syn::Stmt]) -> Option<(usize, u64)> {
    let [
        syn::Stmt::Local(local),
        syn::Stmt::Expr(Expr::ForLoop(loop_), _),
    ] = pair
    else {
        return None;
    };
    if !local.attrs.is_empty() || !loop_.attrs.is_empty() {
        return None;
    }
    let syn::Pat::Ident(binding) = &local.pat else {
        return None;
    };
    if binding.mutability.is_none() || binding.by_ref.is_some() || binding.subpat.is_some() {
        return None;
    }
    let init = local.init.as_ref()?;
    let Expr::Call(call) = strip_parens(&init.expr) else {
        return None;
    };
    let Expr::Path(function) = call.func.as_ref() else {
        return None;
    };
    if function.qself.is_some()
        || !call.args.is_empty()
        || known_path(&function.path, true) != Some("Vec")
    {
        return None;
    }
    let Expr::Range(range) = strip_parens(&loop_.expr) else {
        return None;
    };
    if !matches!(&range.limits, syn::RangeLimits::HalfOpen(_)) {
        return None;
    }
    let start = literal_length(range.start.as_deref()?)?;
    let end = literal_length(range.end.as_deref()?)?;
    let count = end.checked_sub(start)?;
    if count < 32 {
        return None;
    }
    let loop_binding = plain_binding(&loop_.pat)?;
    if loop_binding == &binding.ident {
        return None;
    }
    let [syn::Stmt::Expr(Expr::MethodCall(push), _)] = loop_.body.stmts.as_slice() else {
        return None;
    };
    if !push.attrs.is_empty()
        || push.method != "push"
        || push.args.len() != 1
        || !matches!(strip_parens(&push.receiver), Expr::Path(path) if path.qself.is_none() && path.path.is_ident(&binding.ident))
        || !matches!(push.args.first().map(strip_parens), Some(Expr::Path(path)) if path.qself.is_none() && path.path.is_ident(loop_binding))
    {
        return None;
    }
    Some((init.expr.span().start().line, count))
}

// Recognize conventional standard-library spellings and known Mutex paths;
// aliases and arbitrary qualified lookalikes are not resolved.
fn known_type_path(path: &TypePath) -> Option<&'static str> {
    if path.qself.is_some() {
        return None;
    }
    known_path(&path.path, false)
}

fn known_type(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Path(path) => known_type_path(path),
        Type::Paren(paren) => known_type(&paren.elem),
        Type::Group(group) => known_type(&group.elem),
        _ => None,
    }
}

fn known_path(path: &Path, constructor: bool) -> Option<&'static str> {
    let count = path.segments.len();
    let take = if constructor {
        if path.segments.last()?.ident != "new" {
            return None;
        }
        count.checked_sub(1)?
    } else {
        count
    };
    let name = path
        .segments
        .iter()
        .take(take)
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    match name.as_str() {
        "Rc" | "std::rc::Rc" | "alloc::rc::Rc" => Some("Rc"),
        "Arc" | "std::sync::Arc" | "alloc::sync::Arc" => Some("Arc"),
        "Box" | "std::boxed::Box" | "alloc::boxed::Box" => Some("Box"),
        "Vec" | "std::vec::Vec" | "alloc::vec::Vec" => Some("Vec"),
        "String" | "std::string::String" | "alloc::string::String" => Some("String"),
        _ => None,
    }
}

fn reference_counted_new(expr: &Expr) -> Option<&'static str> {
    let Expr::Call(call) = strip_parens(expr) else {
        return None;
    };
    let Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    if path.qself.is_some() || call.args.len() != 1 {
        return None;
    }
    known_path(&path.path, true).filter(|owner| matches!(*owner, "Rc" | "Arc"))
}

fn plain_binding(pattern: &syn::Pat) -> Option<&syn::Ident> {
    let syn::Pat::Ident(binding) = pattern else {
        return None;
    };
    (binding.attrs.is_empty()
        && binding.by_ref.is_none()
        && binding.mutability.is_none()
        && binding.subpat.is_none())
    .then_some(&binding.ident)
}

// Unknown uses, macros, nested items and shadowing invalidate the candidate.
struct ReadUses<'a> {
    binding: &'a syn::Ident,
    read: bool,
    other: bool,
}

impl<'a> ReadUses<'a> {
    fn new(binding: &'a syn::Ident) -> Self {
        Self {
            binding,
            read: false,
            other: false,
        }
    }
}

impl<'ast> Visit<'ast> for ReadUses<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if self.other || conditional_expression(expr) {
            self.other = true;
            return;
        }
        visit::visit_expr(self, expr);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if conditional_attributes(&local.attrs) {
            self.other = true;
            return;
        }
        visit::visit_local(self, local);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if conditional_attributes(&arm.attrs) {
            self.other = true;
            return;
        }
        visit::visit_arm(self, arm);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if let Expr::Path(path) = strip_parens(&call.receiver)
            && path.qself.is_none()
            && path.path.is_ident(self.binding)
            && call.args.is_empty()
            && call.turbofish.is_none()
            && (is_read_only_borrow_method(&call.method.to_string())
                || matches!(call.method.to_string().as_str(), "len" | "is_empty"))
        {
            self.read = true;
            return;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        if path.qself.is_none() && path.path.is_ident(self.binding) {
            self.other = true;
        }
        visit::visit_expr_path(self, path);
    }

    fn visit_pat_ident(&mut self, pattern: &'ast syn::PatIdent) {
        if &pattern.ident == self.binding {
            self.other = true;
        }
        visit::visit_pat_ident(self, pattern);
    }

    fn visit_macro(&mut self, _: &'ast syn::Macro) {
        self.other = true;
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {
        self.other = true;
    }

    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {
        self.other = true;
    }

    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {
        self.other = true;
    }
}

fn primitive_width(name: &str) -> Option<u64> {
    match name {
        "u8" | "i8" | "bool" => Some(1),
        "u16" | "i16" => Some(2),
        "u32" | "i32" | "f32" | "char" => Some(4),
        "u64" | "i64" | "f64" => Some(8),
        "u128" | "i128" => Some(16),
        _ => None,
    }
}

fn literal_length(expr: &Expr) -> Option<u64> {
    u64::try_from(unsigned_literal(expr)?.0).ok()
}

fn fixed_array_size(ty: &Type) -> Option<u64> {
    let Type::Array(array) = ty else { return None };
    let Type::Path(element) = array.elem.as_ref() else {
        return None;
    };
    if element.qself.is_some() || element.path.segments.len() != 1 {
        return None;
    }
    primitive_width(&element.path.segments[0].ident.to_string())?
        .checked_mul(literal_length(&array.len)?)
}

// Keep the lookup candidate local: no intervening mutation, nested branch,
// method-based receiver identity, or unrelated key is assumed equivalent.
fn immediate_same_key_insert(expression: &ExprIf) -> Option<String> {
    if expression.else_branch.is_some() {
        return None;
    }
    let Expr::Unary(negated) = strip_parens(&expression.cond) else {
        return None;
    };
    if !matches!(&negated.op, UnOp::Not(_)) {
        return None;
    }
    let Expr::MethodCall(check) = strip_parens(&negated.expr) else {
        return None;
    };
    if check.method != "contains_key"
        || !check.attrs.is_empty()
        || check.args.len() != 1
        || check.turbofish.is_some()
    {
        return None;
    }
    let [syn::Stmt::Expr(Expr::MethodCall(insert), _)] = expression.then_branch.stmts.as_slice()
    else {
        return None;
    };
    if insert.method != "insert"
        || !insert.attrs.is_empty()
        || insert.args.len() != 2
        || insert.turbofish.is_some()
    {
        return None;
    }
    let receiver = stable_receiver(&check.receiver)?;
    if stable_receiver(&insert.receiver)? != receiver {
        return None;
    }
    let checked = match strip_parens(check.args.first()?) {
        Expr::Reference(reference) if reference.mutability.is_none() => {
            strip_parens(&reference.expr)
        }
        expression => expression,
    };
    let inserted = match strip_parens(insert.args.first()?) {
        Expr::MethodCall(clone)
            if clone.method == "clone"
                && clone.args.is_empty()
                && clone.turbofish.is_none()
                && clone.attrs.is_empty()
                && local_path_name(&clone.receiver).is_some() =>
        {
            strip_parens(&clone.receiver)
        }
        expression => expression,
    };
    let same_key = match (local_path_name(checked), local_path_name(inserted)) {
        (Some(left), Some(right)) => left == right,
        _ => match (simple_literal_key(checked), simple_literal_key(inserted)) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        },
    };
    same_key.then_some(receiver)
}

fn stable_receiver(expression: &Expr) -> Option<String> {
    match strip_parens(expression) {
        Expr::Path(path) if path.qself.is_none() => path.path.get_ident().map(ToString::to_string),
        Expr::Field(field) => {
            let base = stable_receiver(&field.base)?;
            let member = match &field.member {
                Member::Named(ident) => ident.to_string(),
                Member::Unnamed(index) => index.index.to_string(),
            };
            Some(format!("{base}.{member}"))
        }
        _ => None,
    }
}

fn simple_literal_key(expression: &Expr) -> Option<String> {
    let Expr::Lit(literal) = strip_parens(expression) else {
        return None;
    };
    if !literal.attrs.is_empty() {
        return None;
    }
    match &literal.lit {
        Lit::Str(value) => Some(format!("str:{:?}", value.value())),
        Lit::Int(value) => Some(format!("int:{value}")),
        Lit::Bool(value) => Some(format!("bool:{}", value.value)),
        Lit::Char(value) => Some(format!("char:{:?}", value.value())),
        Lit::Byte(value) => Some(format!("byte:{}", value.value())),
        _ => None,
    }
}

fn slice_membership(call: &ExprMethodCall) -> bool {
    call.method == "contains"
        && call.args.len() == 1
        && call.turbofish.is_none()
        && call.attrs.is_empty()
        && matches!(strip_parens(&call.receiver), Expr::MethodCall(view)
            if view.method == "as_slice" && view.args.is_empty() && view.turbofish.is_none()
                && view.attrs.is_empty() && local_path_name(&view.receiver).is_some())
}

fn slice_filter_predicate(expression: &Expr) -> bool {
    let Expr::Closure(closure) = strip_parens(expression) else {
        return false;
    };
    if closure.inputs.len() != 1 || closure.asyncness.is_some() || !closure.attrs.is_empty() {
        return false;
    }
    let Some(binding) = closure.inputs.first().and_then(plain_binding) else {
        return false;
    };
    let Expr::MethodCall(call) = strip_parens(&closure.body) else {
        return false;
    };
    slice_membership(call)
        && matches!(call.args.first().map(strip_parens), Some(Expr::Unary(deref))
            if matches!(&deref.op, UnOp::Deref(_))
                && local_path_name(&deref.expr) == Some(binding))
        && matches!(strip_parens(&call.receiver), Expr::MethodCall(view)
            if local_path_name(&view.receiver) != Some(binding))
}

fn cloned_into_iter(expression: &Expr) -> bool {
    matches!(strip_parens(expression), Expr::MethodCall(iter)
        if iter.method == "into_iter" && iter.args.is_empty() && iter.turbofish.is_none()
            && iter.attrs.is_empty()
            && matches!(strip_parens(&iter.receiver), Expr::MethodCall(clone)
                if clone.method == "clone" && clone.args.is_empty() && clone.turbofish.is_none()
                    && clone.attrs.is_empty()))
}

#[derive(Clone, Copy)]
enum SortKeyConversion {
    Item,
    FieldOrTuple,
}

fn string_sort_key(expression: &Expr) -> Option<SortKeyConversion> {
    let Expr::Closure(closure) = strip_parens(expression) else {
        return None;
    };
    if closure.inputs.len() != 1 || closure.asyncness.is_some() || !closure.attrs.is_empty() {
        return None;
    }
    let binding = closure.inputs.first().and_then(plain_binding)?;
    // A single expression block preserves the exact key expression.
    let body = match strip_parens(&closure.body) {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            let [syn::Stmt::Expr(tail, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            strip_parens(tail)
        }
        body => body,
    };
    if let Some(conversion) = string_key_component(body, binding) {
        return Some(conversion);
    }
    let Expr::Tuple(tuple) = body else {
        return None;
    };
    // Flat tuple keys only, with a fixed bound on inspection. No guesses
    // about clone cost or arbitrary computed receivers or nested adapters.
    (tuple.attrs.is_empty()
        && tuple.elems.len() <= 8
        && tuple
            .elems
            .iter()
            .any(|part| string_key_component(part, binding).is_some()))
    .then_some(SortKeyConversion::FieldOrTuple)
}

fn string_key_component(expression: &Expr, binding: &syn::Ident) -> Option<SortKeyConversion> {
    let Expr::MethodCall(call) = strip_parens(expression) else {
        return None;
    };
    if call.method != "to_string"
        || !call.args.is_empty()
        || call.turbofish.is_some()
        || !call.attrs.is_empty()
    {
        return None;
    }
    if local_path_name(&call.receiver) == Some(binding) {
        return Some(SortKeyConversion::Item);
    }
    let receiver = match strip_parens(&call.receiver) {
        Expr::MethodCall(accessor)
            if accessor.method == "as_str"
                && accessor.args.is_empty()
                && accessor.turbofish.is_none()
                && accessor.attrs.is_empty() =>
        {
            strip_parens(&accessor.receiver)
        }
        receiver => receiver,
    };
    matches!(receiver, Expr::Field(field)
        if field.attrs.is_empty() && matches!(&field.member, Member::Named(_))
            && local_path_name(&field.base) == Some(binding))
    .then_some(SortKeyConversion::FieldOrTuple)
}

fn linear_dedup_loop(loop_: &ExprForLoop) -> Option<usize> {
    let binding = plain_binding(&loop_.pat)?;
    let [syn::Stmt::Expr(Expr::If(branch), _)] = loop_.body.stmts.as_slice() else {
        return None;
    };
    if !branch.attrs.is_empty() || branch.else_branch.is_some() {
        return None;
    }
    let Expr::Unary(negated) = strip_parens(&branch.cond) else {
        return None;
    };
    if !matches!(&negated.op, UnOp::Not(_)) {
        return None;
    }
    let Expr::MethodCall(check) = strip_parens(&negated.expr) else {
        return None;
    };
    let receiver = local_path_name(&check.receiver)?;
    if receiver == binding
        || check.method != "contains"
        || check.args.len() != 1
        || check.turbofish.is_some()
        || !check.attrs.is_empty()
        || !matches!(check.args.first().map(strip_parens), Some(Expr::Reference(reference))
            if reference.mutability.is_none() && local_path_name(&reference.expr) == Some(binding))
    {
        return None;
    }
    let [syn::Stmt::Expr(Expr::MethodCall(push), _)] = branch.then_branch.stmts.as_slice() else {
        return None;
    };
    if push.method != "push"
        || push.args.len() != 1
        || push.turbofish.is_some()
        || !push.attrs.is_empty()
        || local_path_name(&push.receiver) != Some(receiver)
        || push.args.first().and_then(local_path_name) != Some(binding)
    {
        return None;
    }
    Some(check.span().start().line)
}

fn receiver_mentions_pin(expression: &Expr) -> bool {
    match strip_parens(expression) {
        Expr::Path(path) => path.path.segments.iter().any(|segment| {
            let name = segment.ident.to_string().to_ascii_lowercase();
            name == "pin" || name == "pinned" || name.starts_with("pin_") || name.ends_with("_pin")
        }),
        Expr::Field(field) => {
            let member = match &field.member {
                Member::Named(ident) => ident.to_string().to_ascii_lowercase(),
                Member::Unnamed(_) => String::new(),
            };
            member == "pin" || member == "pinned" || receiver_mentions_pin(&field.base)
        }
        Expr::Reference(reference) => receiver_mentions_pin(&reference.expr),
        Expr::Unary(unary) => receiver_mentions_pin(&unary.expr),
        Expr::MethodCall(call) => receiver_mentions_pin(&call.receiver),
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Path(function) => function
                .path
                .segments
                .iter()
                .any(|segment| segment.ident == "Pin"),
            _ => false,
        },
        _ => false,
    }
}

fn packed_repr_line(attributes: &[syn::Attribute]) -> Option<usize> {
    attributes.iter().find_map(|attribute| {
        if !attribute.path().is_ident("repr") {
            return None;
        }
        let metas = attribute
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .ok()?;
        metas
            .iter()
            .any(|meta| match meta {
                Meta::Path(path) => path.is_ident("packed"),
                Meta::List(list) => list.path.is_ident("packed"),
                Meta::NameValue(value) => value.path.is_ident("packed"),
            })
            .then(|| attribute.span().start().line)
    })
}

fn literal_string_replacement_run(
    mut call: &ExprMethodCall,
) -> Option<(proc_macro2::LineColumn, bool)> {
    let mut patterns = BTreeSet::new();
    let mut replacements = BTreeSet::new();
    let mut distinct = true;
    for count in 1..=16 {
        if call.method != "replace"
            || call.args.len() != 2
            || call.turbofish.is_some()
            || !call.attrs.is_empty()
        {
            return None;
        }
        let mut literals = call.args.iter().map(|arg| {
            if conditional_expression(arg) {
                return None;
            }
            match strip_parens(arg) {
                Expr::Lit(literal) if literal.attrs.is_empty() => match &literal.lit {
                    Lit::Str(value) => Some(value.value()),
                    _ => None,
                },
                _ => None,
            }
        });
        let pattern = literals.next()??;
        let replacement = literals.next()??;
        if pattern.is_empty() {
            return None;
        }
        distinct &= patterns.insert(pattern) & replacements.insert(replacement);
        if !conditional_expression(&call.receiver)
            && let Expr::MethodCall(previous) = strip_parens(&call.receiver)
            && previous.method == "replace"
        {
            call = previous;
            continue;
        }
        return (count >= 4).then(|| (call.method.span().start(), distinct));
    }
    None
}

fn redundant_whitespace_adapter(call: &ExprMethodCall) -> Option<&'static str> {
    if (call.method != "filter" && call.method != "map")
        || !call.attrs.is_empty()
        || call.args.len() != 1
        || call.turbofish.is_some()
        || conditional_expression(&call.receiver)
    {
        return None;
    }
    let Expr::MethodCall(split) = strip_parens(&call.receiver) else {
        return None;
    };
    if !split.attrs.is_empty() || !split.args.is_empty() || split.turbofish.is_some() {
        return None;
    }
    let argument = call
        .args
        .first()
        .filter(|arg| !conditional_expression(arg))?;
    if call.method == "filter"
        && (split.method == "split_whitespace" || split.method == "split_ascii_whitespace")
        && nonempty_token_predicate(argument)
    {
        Some(
            "The standard whitespace split produces no empty tokens, so this exact nonempty predicate cannot remove any.",
        )
    } else if call.method == "map"
        && split.method == "split_whitespace"
        && matches!(strip_parens(argument), Expr::Path(path)
            if path.attrs.is_empty() && path.qself.is_none()
                && path_matches(&path.path, &["str::trim", "std::primitive::str::trim", "core::primitive::str::trim"]))
    {
        Some(
            "The standard Unicode whitespace split already excludes whitespace at each token boundary, so str::trim leaves each token unchanged.",
        )
    } else {
        None
    }
}

fn nonempty_token_predicate(expression: &Expr) -> bool {
    let Expr::Closure(closure) = strip_parens(expression) else {
        return false;
    };
    if !closure.attrs.is_empty()
        || closure.inputs.len() != 1
        || closure.asyncness.is_some()
        || conditional_expression(&closure.body)
    {
        return false;
    }
    let Some(binding) = closure.inputs.first().and_then(plain_binding) else {
        return false;
    };
    let Expr::Unary(negated) = strip_parens(&closure.body) else {
        return false;
    };
    negated.attrs.is_empty()
        && matches!(&negated.op, UnOp::Not(_))
        && !conditional_expression(&negated.expr)
        && matches!(strip_parens(&negated.expr), Expr::MethodCall(check)
            if check.attrs.is_empty() && check.method == "is_empty"
                && check.args.is_empty() && check.turbofish.is_none()
                && local_path_name(&check.receiver) == Some(binding))
}

fn joins_temporary_whitespace_tokens(join: &ExprMethodCall, collect: &ExprMethodCall) -> bool {
    if join.method != "join"
        || !join.attrs.is_empty()
        || join.args.len() != 1
        || join.turbofish.is_some()
        || conditional_expression(&join.receiver)
        || !collect.attrs.is_empty()
        || !is_explicit_vec_collect(collect)
    {
        return false;
    }
    let Some(separator) = join.args.first().filter(|arg| !conditional_expression(arg)) else {
        return false;
    };
    matches!(strip_parens(separator), Expr::Lit(literal)
        if literal.attrs.is_empty()
            && matches!(&literal.lit, Lit::Str(value) if value.value() == " "))
        && !conditional_expression(&collect.receiver)
        && matches!(strip_parens(&collect.receiver), Expr::MethodCall(split)
            if split.attrs.is_empty()
                && split.method == "split_whitespace"
                && split.args.is_empty()
                && split.turbofish.is_none())
}

fn is_explicit_vec_collect(call: &ExprMethodCall) -> bool {
    if call.method != "collect" || !call.args.is_empty() {
        return false;
    }
    let Some(arguments) = &call.turbofish else {
        return false;
    };
    arguments.args.len() == 1
        && matches!(
            arguments.args.first(),
            Some(GenericArgument::Type(ty)) if known_type(ty) == Some("Vec")
        )
}

fn is_read_only_borrow_method(method: &str) -> bool {
    matches!(
        method,
        "as_ref" | "as_str" | "as_bytes" | "as_slice" | "iter"
    )
}

fn owned_deserialization_type_parameters(signature: &Signature) -> BTreeSet<String> {
    let mut names = BTreeSet::new();

    for parameter in &signature.generics.params {
        match parameter {
            GenericParam::Type(parameter)
                if parameter.bounds.iter().any(is_owned_deserialization_bound) =>
            {
                names.insert(parameter.ident.to_string());
            }
            _ => {}
        }
    }

    if let Some(where_clause) = &signature.generics.where_clause {
        for predicate in &where_clause.predicates {
            let WherePredicate::Type(predicate) = predicate else {
                continue;
            };
            let Type::Path(path) = &predicate.bounded_ty else {
                continue;
            };
            if path.qself.is_none()
                && path.path.segments.len() == 1
                && predicate.bounds.iter().any(is_owned_deserialization_bound)
            {
                names.insert(path.path.segments[0].ident.to_string());
            }
        }
    }

    names
}

fn is_owned_deserialization_bound(bound: &TypeParamBound) -> bool {
    let TypeParamBound::Trait(bound) = bound else {
        return false;
    };
    let Some(last) = bound.path.segments.last() else {
        return false;
    };
    if last.ident == "DeserializeOwned" {
        return true;
    }
    if last.ident != "Deserialize" {
        return false;
    }

    let Some(lifetimes) = &bound.lifetimes else {
        return false;
    };
    let bound_lifetimes: BTreeSet<_> = lifetimes
        .lifetimes
        .iter()
        .filter_map(|parameter| match parameter {
            GenericParam::Lifetime(parameter) => Some(parameter.lifetime.ident.to_string()),
            _ => None,
        })
        .collect();
    let PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return false;
    };

    arguments.args.iter().any(|argument| match argument {
        GenericArgument::Lifetime(lifetime) => {
            bound_lifetimes.contains(&lifetime.ident.to_string())
        }
        _ => false,
    })
}

#[derive(Default)]
struct BorrowedInputVisitor {
    found: bool,
}

impl<'ast> Visit<'ast> for BorrowedInputVisitor {
    fn visit_type_reference(&mut self, item: &'ast syn::TypeReference) {
        if item.mutability.is_none() && is_borrowable_deserialization_input(&item.elem) {
            self.found = true;
        }
        visit::visit_type_reference(self, item);
    }
}

fn is_borrowable_deserialization_input(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => {
            if path.qself.is_some() {
                return false;
            }
            let Some(last) = path.path.segments.last() else {
                return false;
            };
            last.ident == "str"
                || last.ident == "String"
                || (last.ident == "Vec"
                    && first_type_argument(&last.arguments).is_some_and(is_u8_type))
        }
        Type::Slice(slice) => is_u8_type(&slice.elem),
        Type::Array(array) => is_u8_type(&array.elem),
        _ => false,
    }
}

fn is_u8_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.qself.is_none()
        && path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "u8")
}

struct TypeParameterUseVisitor<'a> {
    candidates: &'a BTreeSet<String>,
    found: bool,
}

impl<'ast> Visit<'ast> for TypeParameterUseVisitor<'_> {
    fn visit_type_path(&mut self, item: &'ast TypePath) {
        if item.qself.is_none()
            && item.path.segments.len() == 1
            && self
                .candidates
                .contains(&item.path.segments[0].ident.to_string())
        {
            self.found = true;
        }
        visit::visit_type_path(self, item);
    }
}

fn is_box_leak(path: &Path) -> bool {
    path_matches(
        path,
        &[
            "Box::leak",
            "std::boxed::Box::leak",
            "alloc::boxed::Box::leak",
        ],
    )
}

fn is_zero(expression: &Expr) -> bool {
    unsigned_literal(expression).is_some_and(|(value, _)| value == 0)
}

// Cover the rustfmt-split SeaORM-shaped read missed by the existing lexical
// rule. Do not infer I/O from arbitrary helper names, or treat explicit IN
// batches as one-row lookups. Do not extend to `.one()` here: the witnessed
// transaction-local reads may depend on sequential writes. Single-line
// terminals remain lexical-owned.
fn multiline_entity_query(awaited: &syn::ExprAwait) -> Option<usize> {
    let Expr::MethodCall(terminal) = strip_parens(&awaited.base) else {
        return None;
    };
    let line = terminal.method.span().start().line;
    if line == awaited.await_token.span.start().line
        || terminal.method != "all"
        || terminal.args.len() != 1
    {
        return None;
    }
    let argument = strip_parens(terminal.args.first()?);
    let argument = match argument {
        Expr::Reference(reference) => strip_parens(&reference.expr),
        other => other,
    };
    let name = match argument {
        Expr::Path(path) if path.qself.is_none() => path.path.get_ident()?,
        Expr::Field(field) if matches!(strip_parens(&field.base), Expr::Path(_)) => {
            let Member::Named(name) = &field.member else {
                return None;
            };
            name
        }
        _ => return None,
    };
    if !["db", "txn", "tx", "transaction", "conn", "pool"]
        .iter()
        .any(|candidate| name == *candidate)
    {
        return None;
    }
    let mut receiver = strip_parens(&terminal.receiver);
    let mut equality_filter = false;
    // Bound the additional chain walk; the regular visitor handles children.
    for _ in 0..16 {
        match receiver {
            Expr::MethodCall(call) if call.method == "filter" && call.args.len() == 1 => {
                let Expr::MethodCall(predicate) = strip_parens(call.args.first()?) else {
                    return None;
                };
                if predicate.method != "eq" || predicate.args.len() != 1 {
                    return None;
                }
                equality_filter = true;
                receiver = strip_parens(&call.receiver);
            }
            Expr::MethodCall(call)
                if call.method == "order_by"
                    || call.method == "order_by_asc"
                    || call.method == "order_by_desc" =>
            {
                receiver = strip_parens(&call.receiver);
            }
            Expr::Call(call) if equality_filter && call.args.is_empty() => {
                let Expr::Path(path) = strip_parens(&call.func) else {
                    return None;
                };
                let mut segments = path.path.segments.iter().rev();
                return (path.qself.is_none()
                    && segments.next().is_some_and(|part| part.ident == "find")
                    && segments
                        .next()
                        .is_some_and(|part| part.ident.to_string().ends_with("Entity")))
                .then_some(line);
            }
            _ => return None,
        }
    }
    None
}

fn strip_parens(mut expression: &Expr) -> &Expr {
    loop {
        expression = match expression {
            Expr::Paren(paren) => &paren.expr,
            Expr::Group(group) => &group.expr,
            _ => return expression,
        };
    }
}

fn is_box_new(path: &Path) -> bool {
    let mut segments = path.segments.iter().rev();
    matches!(
        (segments.next(), segments.next()),
        (Some(last), Some(owner)) if last.ident == "new" && owner.ident == "Box"
    )
}

fn is_heap_collection_constructor(expression: &Expr) -> bool {
    match strip_parens(expression) {
        Expr::Macro(mac) => mac
            .mac
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "vec"),
        Expr::Call(call) => {
            let Expr::Path(function) = call.func.as_ref() else {
                return false;
            };
            let mut segments = function.path.segments.iter().rev();
            let Some(method) = segments.next() else {
                return false;
            };
            let Some(owner) = segments.next() else {
                return false;
            };
            matches!(owner.ident.to_string().as_str(), "Vec" | "String")
                && matches!(
                    method.ident.to_string().as_str(),
                    "new" | "with_capacity" | "from" | "from_iter"
                )
        }
        Expr::MethodCall(call) => matches!(call.method.to_string().as_str(), "to_vec" | "to_owned"),
        _ => false,
    }
}

fn first_type_argument(arguments: &PathArguments) -> Option<&Type> {
    let PathArguments::AngleBracketed(arguments) = arguments else {
        return None;
    };
    arguments.args.iter().find_map(|argument| match argument {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

fn simple_type_name(ty: &Type) -> Option<String> {
    let Type::Path(path) = ty else {
        return None;
    };
    path.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
}
