//! The Messenger GraphQL owner has two concrete service origins: its local
//! constructor and the schema-attached runtime service. The immediate next
//! statement can contain direct calls or the owner's two pagination branches.
use super::{Symbols, binding, direct, ident, imports, path_matches, raw_argument, sink_call};
use crate::syntax::{conditional_attributes, expression_attributes};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt};

#[derive(Clone, Copy)]
enum Receiver {
    Service,
    Runtime,
}

impl Receiver {
    fn name(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Runtime => "runtime",
        }
    }

    fn matches(self, expression: &Expr) -> bool {
        match self {
            Self::Service => ident(expression).is_some_and(|name| name == "service"),
            Self::Runtime => matches!(expression, Expr::Field(field)
                if !conditional_attributes(&field.attrs)
                    && matches!(&field.member, syn::Member::Named(name) if name == "service")
                    && ident(&field.base).is_some_and(|name| name == "runtime")),
        }
    }
}

fn local<'a>(statement: &'a Stmt, expected: &str) -> Option<&'a Expr> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let init = local.init.as_ref()?;
    if conditional_attributes(&local.attrs)
        || !binding(&local.pat).is_some_and(|name| name == expected)
        || init.diverge.is_some()
    {
        return None;
    }
    direct(&init.expr)
}

fn service_constructor(statement: &Stmt, imported: bool) -> bool {
    let Some(Expr::Call(call)) = local(statement, "service") else {
        return false;
    };
    call.args.len() == 2
        && matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none()
            && ((imported && path_matches(&path.path, &["MessengerService", "new"]))
                || path_matches(&path.path, &["crate", "services", "MessengerService", "new"])))
}

fn runtime_constructor(statement: &Stmt, imported: bool) -> bool {
    let Some(Expr::Try(propagate)) = local(statement, "runtime") else {
        return false;
    };
    let Some(Expr::MethodCall(data)) = direct(&propagate.expr) else {
        return false;
    };
    let Some(arguments) = &data.turbofish else {
        return false;
    };
    data.method == "data"
        && data.args.is_empty()
        && ident(&data.receiver).is_some_and(|name| name == "ctx")
        && imported
        && arguments.args.len() == 1
        && matches!(arguments.args.first(), Some(syn::GenericArgument::Type(syn::Type::Path(ty)))
            if ty.qself.is_none() && ty.path.is_ident("MessengerGraphqlRuntimeData"))
}

// Exact owner builder shadow: both branches preserve MessengerService.
fn device_builder(statement: &Stmt) -> bool {
    let Some(Expr::If(branch)) = local(statement, "service") else {
        return false;
    };
    let Expr::Let(condition) = branch.cond.as_ref() else {
        return false;
    };
    let syn::Pat::TupleStruct(some) = condition.pat.as_ref() else {
        return false;
    };
    if conditional_attributes(&condition.attrs)
        || conditional_attributes(&some.attrs)
        || some.qself.is_some()
        || !some.path.is_ident("Some")
        || some.elems.len() != 1
        || !ident(&condition.expr).is_some_and(|name| name == "device_registry")
    {
        return false;
    }
    let Some(registry) = some.elems.first().and_then(binding) else {
        return false;
    };
    let [Stmt::Expr(tail, None)] = branch.then_branch.stmts.as_slice() else {
        return false;
    };
    matches!(direct(tail), Some(Expr::MethodCall(call))
        if call.method == "with_device_keys" && call.args.len() == 1
            && call.turbofish.is_none() && Receiver::Service.matches(&call.receiver)
            && call.args.first().and_then(ident) == Some(registry))
        && branch
            .else_branch
            .as_ref()
            .and_then(|(_, expr)| direct(expr))
            .is_some_and(|expr| Receiver::Service.matches(expr))
}

fn service_result(expr: &Expr, receiver: Receiver) -> bool {
    let Some(Expr::Await(wait)) = direct(expr) else {
        return false;
    };
    let Some(Expr::MethodCall(call)) = direct(&wait.base) else {
        return false;
    };
    let arity = match call.method.to_string().as_str() {
        "get_overview_counts" => 1,
        "list_channels_summary"
        | "create_conversation"
        | "send_message"
        | "fast_sync"
        | "list_messages"
        | "update_cursor"
        | "delete_message" => 3,
        "list_conversations" | "edit_message" => 4,
        _ => return false,
    };
    call.turbofish.is_none() && call.args.len() == arity && receiver.matches(&call.receiver)
}

struct Candidate<'a> {
    receiver: Receiver,
    symbols: &'a Symbols,
    ambiguous: bool,
    lines: Vec<usize>,
}

impl<'ast> Visit<'ast> for Candidate<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }

    fn visit_local(&mut self, item: &'ast syn::Local) {
        if !conditional_attributes(&item.attrs) {
            visit::visit_local(self, item);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !conditional_attributes(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.ambiguous |= pat.ident == self.receiver.name();
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let mut pending = vec![mac.tokens.clone().into_iter()];
        while let Some(iter) = pending.last_mut() {
            match iter.next() {
                Some(proc_macro2::TokenTree::Ident(name)) if name == self.receiver.name() => {
                    self.ambiguous = true;
                    return;
                }
                Some(proc_macro2::TokenTree::Group(group)) => {
                    pending.push(group.stream().into_iter())
                }
                Some(_) => {}
                None => {
                    pending.pop();
                }
            }
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "map_err"
            && call.turbofish.is_none()
            && call.args.len() == 1
            && service_result(&call.receiver, self.receiver)
            && let Some(Expr::Closure(closure)) = call.args.first().and_then(direct)
            && closure.asyncness.is_none()
            && closure.inputs.len() == 1
            && let Some(error) = closure.inputs.first().and_then(binding)
            && let Some(sink) = sink_call(&closure.body)
            && self.symbols.sink(sink).is_some()
            && sink
                .args
                .first()
                .is_some_and(|argument| raw_argument(argument, error))
        {
            self.lines.push(sink.span().start().line);
        }
        visit::visit_expr_method_call(self, call);
    }
}

pub(super) struct Origins {
    service: bool,
    runtime: bool,
    context: bool,
}

impl Origins {
    pub(super) fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            service: imported(&["crate", "services", "MessengerService"]),
            runtime: imported(&["super", "runtime_data", "MessengerGraphqlRuntimeData"]),
            context: imported(&["async_graphql", "Context"]),
        }
    }
}

fn admitted_context(sig: &syn::Signature, imported: bool) -> bool {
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

pub(super) fn scan(
    origins: &Origins,
    sig: &syn::Signature,
    block: &syn::Block,
    symbols: &Symbols,
) -> Vec<usize> {
    let runtime = origins.runtime && admitted_context(sig, origins.context);
    let mut lines = Vec::new();
    for (index, statement) in block.stmts.iter().enumerate() {
        let (receiver, next) = if service_constructor(statement, origins.service) {
            let next = index + 1;
            let next = if block.stmts.get(next).is_some_and(device_builder) {
                next + 1
            } else {
                next
            };
            (Receiver::Service, next)
        } else if runtime_constructor(statement, runtime) {
            (Receiver::Runtime, index + 1)
        } else {
            continue;
        };
        let Some(statement) = block.stmts.get(next) else {
            continue;
        };
        let mut candidate = Candidate {
            receiver,
            symbols,
            ambiguous: false,
            lines: Vec::new(),
        };
        candidate.visit_stmt(statement);
        if !candidate.ambiguous {
            lines.extend(candidate.lines);
        }
    }
    lines
}
