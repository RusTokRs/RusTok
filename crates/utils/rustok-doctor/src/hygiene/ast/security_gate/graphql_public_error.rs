//! Source evidence for the RusToK GraphQL error-message boundary. The
//! internal-error code does not sanitize its public message.
mod ai_assignments;
mod alloy;
mod messenger;
mod newsletter;
mod pages_authoring;
use super::public_error_common::error_arm;
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt};

fn names_graphql_module(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Path(path) => {
            matches!(&*path.tree, syn::UseTree::Name(name) if name.ident == "self" && path.ident == "async_graphql")
                || names_graphql_module(&path.tree)
        }
        syn::UseTree::Name(name) => name.ident == "async_graphql",
        syn::UseTree::Rename(rename) => rename.rename == "async_graphql",
        syn::UseTree::Group(group) => group.items.iter().any(names_graphql_module),
        syn::UseTree::Glob(_) => false,
    }
}

struct Symbols {
    error: bool,
    field_error: bool,
    graphql_error: bool,
    pages_error: bool,
    entity: bool,
    error_extensions: bool,
}

impl Symbols {
    fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                    if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            error: imported(&["async_graphql", "Error"]),
            field_error: imported(&["async_graphql", "FieldError"]),
            graphql_error: imported(&["rustok_api", "graphql", "GraphQLError"]),
            pages_error: imported(&["crate", "PagesError"]),
            entity: imported(&["sea_orm", "EntityTrait"]),
            error_extensions: imported(&["async_graphql", "ErrorExtensions"])
                && !file.items.iter().any(|item| match item {
                    Item::Mod(module) => module.ident == "async_graphql",
                    Item::Use(item) => names_graphql_module(&item.tree),
                    Item::ExternCrate(item) => item
                        .rename
                        .as_ref()
                        .is_some_and(|(_, name)| name == "async_graphql"),
                    _ => false,
                }),
        }
    }

    fn graphql_type(&self, path: &syn::Path) -> bool {
        path_matches(path, &["async_graphql", "Error"])
            || path_matches(path, &["async_graphql", "FieldError"])
            || (self.error && path.is_ident("Error"))
            || (self.field_error && path.is_ident("FieldError"))
    }

    fn graphql_constructor(&self, path: &syn::Path, method: &str) -> bool {
        path_matches(path, &["async_graphql", "Error", method])
            || path_matches(path, &["async_graphql", "FieldError", method])
            || (self.error && path_matches(path, &["Error", method]))
            || (self.field_error && path_matches(path, &["FieldError", method]))
    }

    fn sink(&self, call: &syn::ExprCall) -> Option<Sink> {
        if call.args.len() != 1 || conditional_attributes(&call.attrs) {
            return None;
        }
        let Expr::Path(path) = direct(&call.func)? else {
            return None;
        };
        if let Some(qself) = &path.qself {
            let syn::Type::Path(ty) = qself.ty.as_ref() else {
                return None;
            };
            if ty.qself.is_none()
                && self.graphql_type(&ty.path)
                && qself.as_token.is_some()
                && qself.position + 1 == path.path.segments.len()
                && (path_matches(
                    &path.path,
                    &["rustok_api", "graphql", "GraphQLError", "internal_error"],
                ) || (self.graphql_error
                    && path_matches(&path.path, &["GraphQLError", "internal_error"])))
            {
                return Some(Sink::Internal);
            }
            return None;
        }
        if self.graphql_error && self.graphql_constructor(&path.path, "internal_error") {
            Some(Sink::Internal)
        } else if self.graphql_constructor(&path.path, "new") {
            Some(Sink::Message)
        } else {
            None
        }
    }

    // A two-statement owner adapter can explicitly classify the database
    // failure without ever selecting a different public message for it.
    fn classified_database_adapter(
        &self,
        sig: &syn::Signature,
        block: &syn::Block,
        pages_owner: bool,
    ) -> Option<(usize, ClassifiedSource)> {
        if !self.error_extensions || !sig.generics.params.is_empty() || sig.inputs.len() != 1 {
            return None;
        }
        let syn::ReturnType::Type(_, output) = &sig.output else {
            return None;
        };
        let syn::Type::Path(output) = output.as_ref() else {
            return None;
        };
        if output.qself.is_some() || !self.graphql_type(&output.path) {
            return None;
        }
        let syn::FnArg::Typed(arg) = sig.inputs.first()? else {
            return None;
        };
        let error = binding(&arg.pat)?;
        let syn::Type::Path(ty) = arg.ty.as_ref() else {
            return None;
        };
        if ty.qself.is_some()
            || !ty
                .path
                .segments
                .last()?
                .ident
                .to_string()
                .ends_with("Error")
        {
            return None;
        }
        let [Stmt::Local(local), Stmt::Expr(tail, semi)] = block.stmts.as_slice() else {
            return None;
        };
        if !local.attrs.is_empty() || (semi.is_some() && !matches!(tail, Expr::Return(_))) {
            return None;
        }
        let code = binding(&local.pat)?;
        let init = local.init.as_ref()?;
        if code == error || init.diverge.is_some() {
            return None;
        }
        let Expr::Match(classification) = direct(&init.expr)? else {
            return None;
        };
        let Expr::Reference(subject) = direct(&classification.expr)? else {
            return None;
        };
        if subject.mutability.is_some() || direct(&subject.expr).and_then(ident) != Some(error) {
            return None;
        }
        // Only the explicitly classified, conventional database variant of
        // this same error type is supported. Storage and other wrappers may
        // intentionally implement a static Display (e.g. Alloy).
        let classified = classification.arms.iter().any(|arm| {
            if !arm.attrs.is_empty() {
                return false;
            }
            let syn::Pat::TupleStruct(pattern) = &arm.pat else {
                return false;
            };
            pattern.qself.is_none()
                && pattern.attrs.is_empty()
                && pattern.elems.len() == 1
                && pattern.path.segments.len() == ty.path.segments.len() + 1
                && pattern.path.segments.last().is_some_and(|segment| segment.ident == "Database")
                && ty.path.segments.iter().zip(&pattern.path.segments).all(|(expected, actual)| {
                    expected.ident == actual.ident && expected.arguments.is_empty() && actual.arguments.is_empty()
                })
                && matches!(pattern.elems.first(), Some(syn::Pat::Wild(_)))
                && matches!(direct(&arm.body), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Str(text)
                    if matches!(text.value().as_str(), "INTERNAL_ERROR" | "INTERNAL_SERVER_ERROR")))
        });
        let source = if classified {
            ClassifiedSource::ExplicitDatabase
        } else if pages_owner
            && ((self.pages_error && ty.path.is_ident("PagesError"))
                || path_matches(&ty.path, &["crate", "PagesError"]))
            && classification.arms.last().is_some_and(|arm| {
                arm.attrs.is_empty()
                    && matches!(&arm.pat, syn::Pat::Wild(wild) if wild.attrs.is_empty())
                    && matches!(direct(&arm.body), Some(Expr::Lit(literal))
                        if matches!(&literal.lit, syn::Lit::Str(text)
                            if text.value() == "PAGES_OPERATION_FAILED"))
            })
        {
            // The verified PagesError::Database Display retains its source.
            // Only this owner's actual literal default classification is
            // interpreted; other wildcard-coded error types stay unknown.
            ClassifiedSource::PagesFallback
        } else {
            return None;
        };
        let Expr::MethodCall(extension) = direct(tail)? else {
            return None;
        };
        if extension.method != "extend_with"
            || extension.turbofish.is_some()
            || extension.args.len() != 1
        {
            return None;
        }
        let Expr::Call(constructor) = direct(&extension.receiver)? else {
            return None;
        };
        if self.sink(constructor) != Some(Sink::Message)
            || !constructor.args.first().is_some_and(|message| {
                matches!(direct(message), Some(Expr::MethodCall(_))) && raw_argument(message, error)
            })
        {
            return None;
        }
        let Expr::Closure(closure) = direct(extension.args.first()?)? else {
            return None;
        };
        if closure.asyncness.is_some()
            || closure.inputs.len() != 2
            || !matches!(closure.inputs.first(), Some(syn::Pat::Wild(_)))
        {
            return None;
        }
        let extensions = binding(closure.inputs.last()?)?;
        if extensions == code || extensions == error {
            return None;
        }
        // The extension closure must only publish the matched code; other
        // effects or transformations are not interpreted.
        let action = match closure.body.as_ref() {
            Expr::Block(body) if body.attrs.is_empty() && body.label.is_none() => {
                match body.block.stmts.as_slice() {
                    [Stmt::Expr(expr, _)] => direct(expr)?,
                    _ => return None,
                }
            }
            expr => direct(expr)?,
        };
        let Expr::MethodCall(set) = action else {
            return None;
        };
        if set.method != "set"
            || set.turbofish.is_some()
            || set.args.len() != 2
            || direct(&set.receiver).and_then(ident) != Some(extensions)
            || !matches!(set.args.first().and_then(direct), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Str(text) if text.value() == "code"))
            || set.args.last().and_then(direct).and_then(ident) != Some(code)
        {
            return None;
        }
        Some((constructor.span().start().line, source))
    }

    // Restrict inferred database provenance to a conventional SeaORM
    // Entity query, not arbitrary calls named "get" or "load".
    fn database_query(&self, expr: &Expr) -> bool {
        if !self.entity {
            return false;
        }
        let Some(Expr::Await(wait)) = direct(expr) else {
            return false;
        };
        let Some(Expr::MethodCall(terminal)) = direct(&wait.base) else {
            return false;
        };
        if !(terminal.method == "all" || terminal.method == "one") || terminal.args.len() != 1 {
            return false;
        }
        let mut receiver = terminal.receiver.as_ref();
        for _ in 0..12 {
            match direct(receiver) {
                Some(Expr::MethodCall(call))
                    if matches!(
                        call.method.to_string().as_str(),
                        "filter"
                            | "limit"
                            | "offset"
                            | "order_by"
                            | "order_by_asc"
                            | "order_by_desc"
                            | "select_only"
                            | "column"
                            | "columns"
                    ) =>
                {
                    receiver = &call.receiver;
                }
                Some(Expr::Call(call)) => {
                    let Some(Expr::Path(path)) = direct(&call.func) else {
                        return false;
                    };
                    let mut segments = path.path.segments.iter().rev();
                    return path.qself.is_none()
                        && segments.next().is_some_and(|segment| {
                            segment.ident == "find" || segment.ident == "find_by_id"
                        })
                        && segments
                            .next()
                            .is_some_and(|segment| segment.ident == "Entity");
                }
                _ => return false,
            }
        }
        false
    }
}

// The canonical AI GraphQL roots call a concrete, crate-qualified owner.
// These exact methods return AiResult (AiError), whose Runtime, Provider,
// Serialization and Transport variants retain internal diagnostics.
// The structured-policy PortError.code and infallible snapshot APIs are
// intentionally excluded; no other service name is inferred.
fn ai_management_result(expr: &Expr) -> bool {
    let Some(Expr::Await(wait)) = direct(expr) else {
        return false;
    };
    let Some(Expr::Call(call)) = direct(&wait.base) else {
        return false;
    };
    let Some(Expr::Path(path)) = direct(&call.func) else {
        return false;
    };
    if path.qself.is_some()
        || path.path.segments.len() != 3
        || path
            .path
            .segments
            .iter()
            .any(|segment| !segment.arguments.is_empty())
        || path.path.segments[0].ident != "crate"
        || path.path.segments[1].ident != "AiManagementService"
    {
        return false;
    }
    let arity = match path.path.segments[2].ident.to_string().as_str() {
        "list_agent_principals"
        | "list_tenant_agent_model_assignments"
        | "list_provider_profiles"
        | "list_tool_profiles"
        | "list_task_profiles"
        | "list_chat_sessions" => 2,
        "list_agent_model_assignments"
        | "list_recent_runs"
        | "get_provider_profile"
        | "chat_session_detail"
        | "create_agent_model_assignment"
        | "create_agent_workflow_run"
        | "deactivate_provider_profile"
        | "create_tool_profile"
        | "create_task_profile"
        | "start_chat_session"
        | "run_task_job"
        | "cancel_run" => 3,
        "create_agent_principal"
        | "update_agent_model_assignment"
        | "list_tool_traces"
        | "update_tool_profile"
        | "update_task_profile"
        | "send_chat_message"
        | "resume_approval"
        | "resolve_agent_workflow_stage_approval" => 4,
        "update_agent_principal" => 5,
        "create_provider_profile" | "test_provider_profile" => 6,
        "update_provider_profile" => 7,
        _ => return false,
    };
    call.args.len() == arity
}

fn admitted_graphql_context(sig: &syn::Signature, imported: bool) -> bool {
    sig.inputs.iter().any(|arg| {
        let syn::FnArg::Typed(arg) = arg else {
            return false;
        };
        let syn::Type::Reference(reference) = arg.ty.as_ref() else {
            return false;
        };
        let syn::Type::Path(ty) = reference.elem.as_ref() else {
            return false;
        };
        !conditional_attributes(&arg.attrs)
            && binding(&arg.pat).is_some_and(|name| name == "ctx")
            && reference.mutability.is_none()
            && ty.qself.is_none()
            && ((imported && ty.path.segments.len() == 1 && ty.path.segments[0].ident == "Context")
                || (ty.path.segments.len() == 2
                    && ty.path.segments[0].ident == "async_graphql"
                    && ty.path.segments[1].ident == "Context"))
    })
}

fn graphql_owner(path: &std::path::Path, file: &syn::File) -> Option<(&'static str, &'static str)> {
    let owner = if path.ends_with("crates/modules/rustok-ai/src/graphql/query.rs") {
        ("AiQuery", "Object")
    } else if path.ends_with("crates/modules/rustok-ai/src/graphql/mutation.rs") {
        ("AiMutation", "Object")
    } else if path.ends_with("crates/modules/rustok-ai/src/graphql/subscription.rs") {
        ("AiSubscription", "Subscription")
    } else if path.ends_with("crates/modules/alloy/src/graphql/query.rs") {
        ("AlloyQuery", "Object")
    } else if path.ends_with("crates/modules/alloy/src/graphql/mutation.rs") {
        ("AlloyMutation", "Object")
    } else if path.ends_with("crates/modules/rustok-messenger/src/graphql/query.rs") {
        ("MessengerQuery", "Object")
    } else if path.ends_with("crates/modules/rustok-messenger/src/graphql/mutation.rs") {
        ("MessengerMutation", "Object")
    } else {
        return None;
    };
    let imported = file.items.iter().any(|item| {
        matches!(item, Item::Use(item) if !conditional_attributes(&item.attrs)
            && imports(&item.tree, &["async_graphql", owner.1]))
    });
    let shadowed = file.items.iter().any(|item| match item {
        Item::Mod(module) => module.ident == "async_graphql",
        Item::Use(item) => names_graphql_module(&item.tree),
        Item::ExternCrate(item) => item
            .rename
            .as_ref()
            .is_some_and(|(_, name)| name == "async_graphql"),
        Item::Type(item) => item.ident == "async_graphql",
        _ => false,
    });
    (imported && !shadowed).then_some(owner)
}

enum ClassifiedSource {
    ExplicitDatabase,
    PagesFallback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sink {
    Internal,
    Message,
}

fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Block(block) if block.label.is_none() => match block.block.stmts.as_slice() {
                [Stmt::Expr(tail, None)] => tail,
                [Stmt::Expr(Expr::Return(ret), Some(_))] if ret.attrs.is_empty() => {
                    ret.expr.as_deref()?
                }
                _ => return None,
            },
            Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
            _ => return Some(expr),
        };
    }
}

fn sink_call(expr: &Expr) -> Option<&syn::ExprCall> {
    let Expr::Call(call) = direct(expr)? else {
        return None;
    };
    if matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none() && path.path.is_ident("Err"))
        && call.args.len() == 1
    {
        let Expr::Call(inner) = direct(call.args.first()?)? else {
            return None;
        };
        Some(inner)
    } else {
        Some(call)
    }
}

fn raw_argument(expr: &Expr, target: &syn::Ident) -> bool {
    let Some(expr) = direct(expr) else {
        return false;
    };
    let expr = if let Expr::Reference(reference) = expr {
        let Some(inner) = direct(&reference.expr) else {
            return false;
        };
        inner
    } else {
        expr
    };
    if ident(expr) == Some(target) {
        return true;
    }
    matches!(expr, Expr::MethodCall(call)
        if call.method == "to_string" && call.args.is_empty()
            && call.turbofish.is_none()
            && !conditional_attributes(&call.attrs)
            && direct(&call.receiver).and_then(ident) == Some(target))
}

struct Scope<'a> {
    symbols: &'a Symbols,
    ai_management: bool,
    alloy_root: Option<&'a syn::Ident>,
    lines: Vec<usize>,
    ambiguous: bool,
}

impl Scope<'_> {
    fn direct_sink(&mut self, expr: &Expr, error: &syn::Ident, backend: bool) {
        let Some(call) = sink_call(expr) else {
            return;
        };
        let Some(sink) = self.symbols.sink(call) else {
            return;
        };
        if (sink == Sink::Internal || backend)
            && call
                .args
                .first()
                .is_some_and(|arg| raw_argument(arg, error))
        {
            self.lines.push(call.span().start().line);
        }
    }
}

impl<'ast> Visit<'ast> for Scope<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !conditional_attributes(&local.attrs) {
            visit::visit_local(self, local);
        }
    }
    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !conditional_attributes(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }
    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }
    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        // A deferred closure is not the selected resolver's direct owner call.
        let previous = self.ai_management;
        let previous_alloy = self.alloy_root.take();
        self.ai_management = false;
        visit::visit_expr_closure(self, closure);
        self.ai_management = previous;
        self.alloy_root = previous_alloy;
    }
    fn visit_expr_async(&mut self, block: &'ast syn::ExprAsync) {
        let previous = self.ai_management;
        let previous_alloy = self.alloy_root.take();
        self.ai_management = false;
        visit::visit_expr_async(self, block);
        self.ai_management = previous;
        self.alloy_root = previous_alloy;
    }
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.ambiguous |= matches!(
            pat.ident.to_string().as_str(),
            "FieldError" | "Error" | "GraphQLError" | "EntityTrait" | "async_graphql"
        );
        visit::visit_pat_ident(self, pat);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "map_err"
            && call.turbofish.is_none()
            && call.args.len() == 1
            && let Some(Expr::Closure(closure)) = call.args.first().and_then(direct)
            && closure.asyncness.is_none()
            && closure.inputs.len() == 1
            && let Some(error) = closure.inputs.first().and_then(binding)
        {
            self.direct_sink(
                &closure.body,
                error,
                self.symbols.database_query(&call.receiver)
                    || (self.ai_management && ai_management_result(&call.receiver))
                    || self
                        .alloy_root
                        .is_some_and(|root| alloy::result(&call.receiver, root)),
            );
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_match(&mut self, item: &'ast syn::ExprMatch) {
        for arm in &item.arms {
            if conditional_attributes(&arm.attrs) {
                continue;
            }
            if let Some((error, backend)) = error_arm(&arm.pat) {
                self.direct_sink(&arm.body, error, backend || (self.alloy_root.is_some_and(|root| alloy::result(&item.expr, root))
                    && matches!(&arm.pat, syn::Pat::TupleStruct(pattern) if pattern.path.is_ident("Err") && pattern.elems.first().and_then(binding).is_some())));
            }
        }
        visit::visit_expr_match(self, item);
    }
}

fn shadowing_generics(generics: &syn::Generics) -> bool {
    generics.params.iter().any(|param| {
        matches!(param, syn::GenericParam::Type(ty)
            if matches!(ty.ident.to_string().as_str(), "FieldError" | "Error" | "GraphQLError" | "EntityTrait" | "async_graphql"))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanContext {
    FreeFunction,
    OtherMethod,
    AiMethod,
    MessengerMethod,
    AlloyMethod,
}

fn raw_finding(line: usize) -> AstFinding {
    AstFinding {
        line,
        pattern_id: RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE,
        rule_name: "Internal Diagnostic Forwarded to GraphQL Message",
        severity: Severity::High,
        message: "A recognized GraphQL error constructor forwards the unclassified internal failure or its string representation directly to the response message. An INTERNAL_ERROR code does not redact its message.".to_owned(),
        suggested_fix: "Choose an owner-approved bounded public error message and preserve safe internal diagnostic context separately. Keep typed validation and deliberate public errors distinct.".to_owned(),
    }
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    let symbols = Symbols::from_file(file);
    let owner = graphql_owner(path, file);
    let ai_query_context = owner.is_some_and(|(name, _)| name == "AiQuery")
        && file.items.iter().any(|item| matches!(item, Item::Use(item) if !conditional_attributes(&item.attrs) && imports(&item.tree, &["async_graphql", "Context"])));
    let alloy_imports = owner
        .filter(|(name, _)| name.starts_with("Alloy"))
        .map(|_| alloy::Imports::from_file(file));
    let messenger_origins = owner
        .filter(|(name, _)| name.starts_with("Messenger"))
        .map(|_| messenger::Origins::from_file(file));
    let mut findings = Vec::new();
    let mut scan = |sig: &syn::Signature,
                    block: &syn::Block,
                    attrs: &[syn::Attribute],
                    context: ScanContext| {
        if is_test_item(attrs) || conditional_attributes(attrs) || shadowing_generics(&sig.generics)
        {
            return;
        }
        let mut scope = Scope {
            symbols: &symbols,
            ai_management: context == ScanContext::AiMethod,
            alloy_root: None,
            lines: Vec::new(),
            ambiguous: false,
        };
        scope.visit_signature(sig);
        if context == ScanContext::AlloyMethod
            && let Some(imports) = &alloy_imports
            && let Some((index, root)) = alloy::root(imports, sig, block)
        {
            for (current, stmt) in block.stmts.iter().enumerate() {
                scope.alloy_root = (current > index).then_some(root);
                scope.visit_stmt(stmt);
            }
        } else {
            scope.visit_block(block);
        }
        if !scope.ambiguous {
            if context == ScanContext::AiMethod
                && owner.is_some_and(|(name, _)| name == "AiQuery")
                && let Some(line) = ai_assignments::scan(sig, block, ai_query_context, &symbols)
                && !scope.lines.contains(&line)
            {
                scope.lines.push(line);
            }
            if context == ScanContext::MessengerMethod
                && let Some(origins) = &messenger_origins
            {
                let mut seen: std::collections::BTreeSet<_> = scope.lines.iter().copied().collect();
                scope.lines.extend(
                    messenger::scan(origins, sig, block, &symbols)
                        .into_iter()
                        .filter(|line| seen.insert(*line)),
                );
            }
            let pages_owner = (path
                .ends_with("crates/modules/rustok-pages/src/graphql/mutation.rs")
                && sig.ident == "map_pages_error")
                || (path.ends_with("crates/modules/rustok-pages/src/graphql/starters.rs")
                    && sig.ident == "starter_error");
            if context == ScanContext::FreeFunction
                && let Some((line, source)) =
                    symbols.classified_database_adapter(sig, block, pages_owner)
            {
                findings.push(AstFinding {
                    line,
                    pattern_id: RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE,
                    rule_name: "Internal Diagnostic Forwarded to GraphQL Message",
                    severity: Severity::High,
                    message: match source {
                        ClassifiedSource::ExplicitDatabase => "The owner explicitly classifies a database error as an internal GraphQL code, but constructs the response message from the whole raw error. Adding the code extension does not redact the message.",
                        ClassifiedSource::PagesFallback => "The recognized Pages error adapter uses a generic operation-failed code, but constructs the response message from the whole error. The Pages database variant retains its internal diagnostic in Display; the code does not redact it.",
                    }.to_owned(),
                    suggested_fix: "Preserve the typed code and map the database variant to an owner-approved bounded public message; keep appropriate internal diagnostics separate.".to_owned(),
                });
            }
            findings.extend(scope.lines.into_iter().map(raw_finding));
        }
    };
    for item in &file.items {
        match item {
            Item::Fn(function) => scan(
                &function.sig,
                &function.block,
                &function.attrs,
                ScanContext::FreeFunction,
            ),
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && !shadowing_generics(&implementation.generics) =>
            {
                let owner_context = owner
                    .filter(|(name, attribute)| {
                        implementation.trait_.is_none()
                            && implementation.generics.params.is_empty()
                            && matches!(implementation.self_ty.as_ref(), syn::Type::Path(ty)
                            if ty.qself.is_none() && ty.path.is_ident(name))
                            && implementation
                                .attrs
                                .iter()
                                .any(|attr| attr.path().is_ident(attribute))
                    })
                    .map_or(ScanContext::OtherMethod, |(name, _)| {
                        if name.starts_with("Messenger") {
                            ScanContext::MessengerMethod
                        } else if name.starts_with("Alloy") {
                            ScanContext::AlloyMethod
                        } else {
                            ScanContext::AiMethod
                        }
                    });
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        scan(
                            &method.sig,
                            &method.block,
                            &method.attrs,
                            if method.sig.asyncness.is_some()
                                && method.sig.generics.params.is_empty()
                            {
                                owner_context
                            } else {
                                ScanContext::OtherMethod
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
    let mut owner_lines = newsletter::scan(path, file, &symbols);
    owner_lines.extend(pages_authoring::scan(path, file, &symbols));
    if !owner_lines.is_empty() {
        let mut seen: std::collections::BTreeSet<_> =
            findings.iter().map(|finding| finding.line).collect();
        findings.extend(
            owner_lines
                .into_iter()
                .filter(|line| seen.insert(*line))
                .map(raw_finding),
        );
    }
    findings
}
