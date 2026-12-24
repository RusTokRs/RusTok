//! File-local Axum error carriers with a visible status/message constructor
//! and a direct response projection. No general type or serialization analysis.
use super::{binding, ident, imports, path_matches};
use crate::syntax::{conditional_attributes, expression_attributes};
use std::collections::BTreeMap;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::{Expr, Item, Member, Stmt, Token};

#[derive(Clone, Copy)]
struct Constructor {
    arity: usize,
    status: Option<usize>, // None means the visible constructor fixes HTTP 500.
    message: usize,
}

#[derive(Default)]
pub(super) struct LocalCarriers(BTreeMap<String, BTreeMap<String, Constructor>>);

struct Imports {
    response: bool,
    json: bool,
    status: bool,
    serialize: bool,
}

impl Imports {
    fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                    if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            response: imported(&["axum", "response", "IntoResponse"]),
            json: imported(&["axum", "Json"]),
            status: imported(&["axum", "http", "StatusCode"]) || imported(&["http", "StatusCode"]),
            serialize: imported(&["serde", "Serialize"]),
        }
    }

    fn response_trait(&self, path: &syn::Path) -> bool {
        path_matches(path, &["axum", "response", "IntoResponse"])
            || (self.response && path.is_ident("IntoResponse"))
    }

    fn json(&self, path: &syn::Path) -> bool {
        path_matches(path, &["axum", "Json"]) || (self.json && path.is_ident("Json"))
    }

    fn status_type(&self, ty: &syn::Type) -> bool {
        matches!(ty, syn::Type::Path(path) if path.qself.is_none()
            && (path_matches(&path.path, &["axum", "http", "StatusCode"])
                || path_matches(&path.path, &["http", "StatusCode"])
                || (self.status && path.path.is_ident("StatusCode"))))
    }

    fn serializable(&self, item: &syn::ItemStruct) -> bool {
        !opaque_attributes(&item.attrs)
            && item.attrs.iter().any(|attr| {
                attr.path().is_ident("derive")
                    && attr
                        .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                        .is_ok_and(|paths| {
                            paths.iter().any(|path| {
                                path_matches(path, &["serde", "Serialize"])
                                    || (self.serialize && path.is_ident("Serialize"))
                            })
                        })
            })
    }
}

fn opaque_attributes(attrs: &[syn::Attribute]) -> bool {
    conditional_attributes(attrs) || attrs.iter().any(|attr| attr.path().is_ident("serde"))
}

fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
            Expr::Block(block) if block.label.is_none() => tail(&block.block)?,
            _ => return Some(expr),
        };
    }
}

fn tail(block: &syn::Block) -> Option<&Expr> {
    match block.stmts.as_slice() {
        [Stmt::Expr(expr, None)] => direct(expr),
        [Stmt::Expr(Expr::Return(ret), Some(_))] if ret.attrs.is_empty() => {
            direct(ret.expr.as_deref()?)
        }
        _ => None,
    }
}

fn field(expr: &Expr, name: &str) -> bool {
    matches!(direct(expr), Some(Expr::Field(field))
        if matches!(&field.member, Member::Named(member) if member == name)
            && direct(&field.base).and_then(ident).is_some_and(|base| base == "self"))
}

fn message_field(expr: &Expr) -> bool {
    if field(expr, "message") {
        return true;
    }
    match direct(expr) {
        Some(Expr::Reference(reference)) => field(&reference.expr, "message"),
        Some(Expr::MethodCall(call)) => {
            (call.method == "as_str" || call.method == "clone")
                && call.args.is_empty()
                && call.turbofish.is_none()
                && field(&call.receiver, "message")
        }
        _ => false,
    }
}

fn local_type(ty: &syn::Type) -> Option<&syn::Ident> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    path.qself
        .is_none()
        .then(|| path.path.get_ident())
        .flatten()
}

fn string_type(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(path) if path.qself.is_none()
        && (path.path.is_ident("String") || path_matches(&path.path, &["std", "string", "String"])))
}

fn named_field<'a>(item: &'a syn::ItemStruct, name: &str) -> Option<&'a syn::Field> {
    let syn::Fields::Named(fields) = &item.fields else {
        return None;
    };
    fields
        .named
        .iter()
        .find(|field| field.ident.as_ref().is_some_and(|id| id == name))
}

fn carrier(item: &syn::ItemStruct, imports: &Imports) -> bool {
    item.generics.params.is_empty()
        && !opaque_attributes(&item.attrs)
        && named_field(item, "status")
            .is_some_and(|field| !opaque_attributes(&field.attrs) && imports.status_type(&field.ty))
        && named_field(item, "message")
            .is_some_and(|field| !opaque_attributes(&field.attrs) && string_type(&field.ty))
}

fn projection(expr: &Expr, structs: &BTreeMap<&str, &syn::ItemStruct>, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    if message_field(expr) {
        return true;
    }
    match direct(expr) {
        Some(Expr::Struct(value)) if value.qself.is_none() && value.rest.is_none() => {
            let Some(name) = value.path.get_ident() else {
                return false;
            };
            let Some(declaration) = structs.get(name.to_string().as_str()) else {
                return false;
            };
            value.fields.iter().any(|field| {
                let Member::Named(member) = &field.member else {
                    return false;
                };
                !opaque_attributes(&field.attrs)
                    && named_field(declaration, &member.to_string())
                        .is_some_and(|decl| !opaque_attributes(&decl.attrs))
                    && projection(&field.expr, structs, depth - 1)
            })
        }
        Some(Expr::Macro(mac))
            if (path_matches(&mac.mac.path, &["vec"])
                || path_matches(&mac.mac.path, &["std", "vec"]))
                && mac.mac.tokens.clone().into_iter().take(65).count() <= 64 =>
        {
            Punctuated::<Expr, Token![,]>::parse_terminated
                .parse2(mac.mac.tokens.clone())
                .is_ok_and(|items| {
                    items.len() <= 4
                        && items
                            .iter()
                            .any(|item| projection(item, structs, depth - 1))
                })
        }
        _ => false,
    }
}

type Methods<'a> = BTreeMap<String, Vec<&'a syn::ImplItemFn>>;

fn method<'a>(methods: &Methods<'a>, name: &str) -> Option<&'a syn::ImplItemFn> {
    let methods = methods.get(name)?;
    if methods.len() == 1 {
        methods.first().copied()
    } else {
        None
    }
}

fn plain_method(method: &syn::ImplItemFn) -> bool {
    !conditional_attributes(&method.attrs)
        && method.sig.generics.params.is_empty()
        && method.sig.asyncness.is_none()
}

fn response_projects_message(
    implementation: &syn::ItemImpl,
    methods: &Methods<'_>,
    imports: &Imports,
    structs: &BTreeMap<&str, &syn::ItemStruct>,
) -> bool {
    let Some(method) = implementation.items.iter().find_map(|item| {
        if let syn::ImplItem::Fn(method) = item
            && method.sig.ident == "into_response"
            && plain_method(method)
        {
            Some(method)
        } else {
            None
        }
    }) else {
        return false;
    };
    // Only the direct Axum tuple conversion, without intervening response
    // mutations, permits this file-local raw-message proof.
    let Some(Expr::MethodCall(call)) = tail(&method.block) else {
        return false;
    };
    if call.method != "into_response" || !call.args.is_empty() || call.turbofish.is_some() {
        return false;
    }
    let Some(Expr::Tuple(tuple)) = direct(&call.receiver) else {
        return false;
    };
    if tuple.elems.len() != 2 || !field(&tuple.elems[0], "status") {
        return false;
    }
    let body = &tuple.elems[1];
    if message_field(body) {
        return true;
    }
    let Some(Expr::Call(json)) = direct(body) else {
        return false;
    };
    let Some(Expr::Path(path)) = direct(&json.func) else {
        return false;
    };
    if path.qself.is_some() || !imports.json(&path.path) || json.args.len() != 1 {
        return false;
    }
    let payload = &json.args[0];
    if projection(payload, structs, 8) {
        return true;
    }
    let Some(Expr::MethodCall(helper)) = direct(payload) else {
        return false;
    };
    if !helper.args.is_empty()
        || helper.turbofish.is_some()
        || direct(&helper.receiver)
            .and_then(ident)
            .is_none_or(|base| base != "self")
    {
        return false;
    }
    // Exactly one visible, nonmutating inherent envelope projection.
    methods.get(&helper.method.to_string()).is_some_and(|candidates| {
        let [helper] = candidates.as_slice() else { return false };
        plain_method(helper)
            && matches!(helper.sig.inputs.first(), Some(syn::FnArg::Receiver(receiver)) if matches!(&receiver.kind, syn::ReceiverKind::Reference(_, _, None)) && receiver.mutability.is_none())
            && helper.sig.inputs.len() == 1
            && tail(&helper.block).is_some_and(|body| projection(body, structs, 8))
    })
}

fn parameters(method: &syn::ImplItemFn) -> Option<Vec<&syn::Ident>> {
    if !plain_method(method) || method.sig.inputs.len() > 8 {
        return None;
    }
    method
        .sig
        .inputs
        .iter()
        .map(|arg| {
            let syn::FnArg::Typed(arg) = arg else {
                return None;
            };
            binding(&arg.pat)
        })
        .collect()
}

fn forwarded_parameter(expr: &Expr, params: &[&syn::Ident]) -> Option<usize> {
    let expr = direct(expr)?;
    let name = match expr {
        Expr::MethodCall(call)
            if call.method == "into" && call.args.is_empty() && call.turbofish.is_none() =>
        {
            direct(&call.receiver).and_then(ident)?
        }
        expr => ident(expr)?,
    };
    params.iter().position(|param| *param == name)
}

fn direct_constructor(
    method: &syn::ImplItemFn,
    type_name: &str,
    status_500: &impl Fn(&Expr) -> bool,
) -> Option<Constructor> {
    let params = parameters(method)?;
    let Expr::Struct(value) = tail(&method.block)? else {
        return None;
    };
    if value.qself.is_some()
        || value.rest.is_some()
        || !(value.path.is_ident("Self")
            || value.path.get_ident().is_some_and(|name| name == type_name))
    {
        return None;
    }
    let get = |name: &str| {
        value
            .fields
            .iter()
            .find(|field| {
                !conditional_attributes(&field.attrs)
                    && matches!(&field.member, Member::Named(member) if member == name)
            })
            .map(|field| &field.expr)
    };
    let status = get("status")?;
    let message = forwarded_parameter(get("message")?, &params)?;
    let status = if status_500(status) {
        None
    } else {
        Some(forwarded_parameter(status, &params)?)
    };
    Some(Constructor {
        arity: params.len(),
        status,
        message,
    })
}

fn wrapper_constructor(
    method: &syn::ImplItemFn,
    constructors: &BTreeMap<String, Constructor>,
    status_500: &impl Fn(&Expr) -> bool,
) -> Option<Constructor> {
    let params = parameters(method)?;
    let Expr::Call(call) = tail(&method.block)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    if path.qself.is_some()
        || path.path.segments.len() != 2
        || path.path.segments[0].ident != "Self"
    {
        return None;
    }
    let base = constructors.get(&path.path.segments[1].ident.to_string())?;
    if call.args.len() != base.arity
        || base
            .status
            .is_some_and(|index| !status_500(&call.args[index]))
    {
        return None;
    }
    let message = forwarded_parameter(&call.args[base.message], &params)?;
    Some(Constructor {
        arity: params.len(),
        status: None,
        message,
    })
}

fn introduces_vec(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Name(name) => name.ident == "vec",
        syn::UseTree::Rename(rename) => rename.rename == "vec",
        syn::UseTree::Path(path) => introduces_vec(&path.tree),
        syn::UseTree::Group(group) => group.items.iter().any(introduces_vec),
        syn::UseTree::Glob(_) => true,
    }
}

impl LocalCarriers {
    pub(super) fn discover(file: &syn::File, status_500: impl Fn(&Expr) -> bool) -> Self {
        let imports = Imports::from_file(file);
        // Most canonical HttpError call sites do not define their own
        // response carrier. Skip the local discovery indexes altogether.
        if !file.items.iter().any(|item| {
            matches!(item, Item::Impl(item) if !conditional_attributes(&item.attrs)
                && item.trait_.as_ref().is_some_and(|(path, _)| imports.response_trait(path)))
        }) {
            return Self::default();
        }
        let mut carriers = BTreeMap::new();
        let mut serializable_owned = BTreeMap::new();
        // A local vec declaration or imported replacement can alter the
        // projection. Unknown glob imports are also conservatively skipped.
        let custom_vec = file.items.iter().any(|item| match item {
            Item::Macro(mac) => mac.ident.as_ref().is_some_and(|name| name == "vec"),
            Item::Use(item) => introduces_vec(&item.tree),
            _ => false,
        });
        for item in &file.items {
            let Item::Struct(item) = item else { continue };
            if carrier(item, &imports) {
                carriers.insert(item.ident.to_string(), item);
            }
            if imports.serializable(item) && !custom_vec {
                serializable_owned.insert(item.ident.to_string(), item);
            }
        }
        if carriers.is_empty() {
            return Self::default();
        }
        // Index only candidate carriers' own methods; do not retain all
        // unrelated inherent methods of a large controller file.
        let mut inherently = BTreeMap::<String, Methods<'_>>::new();
        let mut responses = BTreeMap::<String, Vec<&syn::ItemImpl>>::new();
        for item in &file.items {
            let Item::Impl(item) = item else { continue };
            if conditional_attributes(&item.attrs) || !item.generics.params.is_empty() {
                continue;
            }
            let Some(name) = local_type(&item.self_ty) else {
                continue;
            };
            let name = name.to_string();
            if !carriers.contains_key(&name) {
                continue;
            }
            if let Some((path, _)) = &item.trait_ {
                if item.modifiers.polarity.is_none() && imports.response_trait(path) {
                    responses.entry(name).or_default().push(item);
                }
            } else {
                let methods = inherently.entry(name).or_default();
                for member in &item.items {
                    if let syn::ImplItem::Fn(method) = member
                        && plain_method(method)
                    {
                        methods
                            .entry(method.sig.ident.to_string())
                            .or_default()
                            .push(method);
                    }
                }
            }
        }
        let serializable = serializable_owned
            .iter()
            .map(|(name, item)| (name.as_str(), *item))
            .collect();
        let mut proven = BTreeMap::new();
        for (name, _) in carriers {
            let (Some(methods), Some(response)) = (inherently.get(&name), responses.get(&name))
            else {
                continue;
            };
            let [response] = response.as_slice() else {
                continue;
            };
            if !response_projects_message(response, methods, &imports, &serializable) {
                continue;
            }
            let mut constructors = BTreeMap::new();
            for key in methods.keys() {
                if let Some(plan) = method(methods, key)
                    .and_then(|method| direct_constructor(method, &name, &status_500))
                {
                    constructors.insert(key.clone(), plan);
                }
            }
            let wrappers: Vec<_> = methods
                .keys()
                .filter_map(|key| {
                    method(methods, key)
                        .and_then(|method| wrapper_constructor(method, &constructors, &status_500))
                        .map(|plan| (key.clone(), plan))
                })
                .collect();
            constructors.extend(wrappers);
            if !constructors.is_empty() {
                proven.insert(name, constructors);
            }
        }
        Self(proven)
    }

    pub(super) fn contains_type(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub(super) fn message<'a>(
        &self,
        call: &'a syn::ExprCall,
        status_500: impl Fn(&Expr) -> bool,
    ) -> Option<&'a Expr> {
        let Expr::Path(path) = direct(&call.func)? else {
            return None;
        };
        if path.qself.is_some() || path.path.segments.len() != 2 {
            return None;
        }
        let plan = self
            .0
            .get(&path.path.segments[0].ident.to_string())?
            .get(&path.path.segments[1].ident.to_string())?;
        if call.args.len() != plan.arity
            || plan
                .status
                .is_some_and(|index| !status_500(&call.args[index]))
        {
            return None;
        }
        call.args.get(plan.message)
    }
}
