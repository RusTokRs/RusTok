//! Scope-bounded review of a configured reqwest client silently replaced
//! with a default client when construction fails. No generic builder names.
use super::{conditional_expression, is_test_item, path_matches, root_import, strip_parens};
use syn::{
    Expr, ExprMethodCall, File, Generics, Item, Signature, Stmt, UseTree,
    visit::{self, Visit},
};

fn configured_fallback(call: &ExprMethodCall, imported: bool) -> bool {
    if call.method != "unwrap_or_default"
        || !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !call.args.is_empty()
    {
        return false;
    }
    let Expr::MethodCall(build) = strip_parens(&call.receiver) else {
        return false;
    };
    if build.method != "build"
        || !build.attrs.is_empty()
        || build.turbofish.is_some()
        || !build.args.is_empty()
    {
        return false;
    }
    let mut receiver = &*build.receiver;
    let mut configured = false;
    for _ in 0..8 {
        if conditional_expression(receiver) {
            return false;
        }
        match strip_parens(receiver) {
            Expr::MethodCall(option)
                if option.attrs.is_empty()
                    && option.turbofish.is_none()
                    && option.args.len() == 1
                    && (option.method == "timeout" || option.method == "redirect") =>
            {
                configured = true;
                receiver = &option.receiver;
            }
            Expr::Call(builder) if builder.attrs.is_empty() && builder.args.is_empty() => {
                let Expr::Path(path) = strip_parens(&builder.func) else {
                    return false;
                };
                return configured
                    && path.qself.is_none()
                    && path
                        .path
                        .segments
                        .iter()
                        .all(|segment| segment.arguments.is_empty())
                    && (path_matches(&path.path, &["reqwest::Client::builder"])
                        || (imported && path_matches(&path.path, &["Client::builder"])));
            }
            _ => return false,
        }
    }
    false
}

fn generic_shadow(generics: &Generics) -> bool {
    generics.params.iter().any(|parameter| match parameter {
        syn::GenericParam::Type(parameter) => {
            parameter.ident == "Client" || parameter.ident == "reqwest"
        }
        syn::GenericParam::Const(parameter) => {
            parameter.ident == "Client" || parameter.ident == "reqwest"
        }
        syn::GenericParam::Lifetime(_) => false,
    })
}

// A renamed import or local module/type can change the meaning of a
// qualified name. Only direct unrenamed imports are attributed.
fn import_shadow(tree: &UseTree, budget: &mut usize) -> bool {
    let Some(next) = budget.checked_sub(1) else {
        return true;
    };
    *budget = next;
    match tree {
        UseTree::Rename(rename) => rename.rename == "reqwest" || rename.rename == "Client",
        UseTree::Name(name) => name.ident == "reqwest",
        UseTree::Path(path) => import_shadow(&path.tree, budget),
        UseTree::Group(group) => group.items.iter().any(|item| import_shadow(item, budget)),
        _ => false,
    }
}

fn scope_shadow(items: &[Item]) -> bool {
    let shadow = |name: &syn::Ident| name == "reqwest" || name == "Client";
    items.iter().any(|item| match item {
        Item::Mod(module) => shadow(&module.ident),
        Item::Struct(item) => shadow(&item.ident),
        Item::Enum(item) => shadow(&item.ident),
        Item::Union(item) => shadow(&item.ident),
        Item::Type(item) => shadow(&item.ident),
        Item::Trait(item) => shadow(&item.ident),
        Item::ExternCrate(item) => item.rename.as_ref().is_some_and(|(_, name)| shadow(name)),
        Item::Use(item) => import_shadow(&item.tree, &mut 256),
        _ => false,
    })
}

struct Review {
    imported: bool,
    remaining: usize,
    unsupported: bool,
    lines: Vec<usize>,
}

impl Review {
    fn charge(&mut self) -> bool {
        let Some(next) = self.remaining.checked_sub(1) else {
            self.unsupported = true;
            return false;
        };
        self.remaining = next;
        !self.unsupported
    }
}

impl<'ast> Visit<'ast> for Review {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if !self.charge() {
            return;
        }
        if super::conditional_statement(stmt) || matches!(stmt, Stmt::Item(_) | Stmt::Macro(_)) {
            self.unsupported = true;
            return;
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !self.charge() {
            return;
        }
        if conditional_expression(expr) {
            self.unsupported = true;
            return;
        }
        if let Expr::MethodCall(call) = expr
            && configured_fallback(call, self.imported)
        {
            self.lines.push(call.method.span().start().line);
        }
        visit::visit_expr(self, expr);
    }

    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
}

fn review_body(
    sig: &Signature,
    attrs: &[syn::Attribute],
    body: &syn::Block,
    imported: bool,
    output: &mut Vec<usize>,
) {
    if is_test_item(attrs) || generic_shadow(&sig.generics) {
        return;
    }
    let mut review = Review {
        imported,
        remaining: 4096,
        unsupported: false,
        lines: Vec::new(),
    };
    review.visit_block(body);
    if !review.unsupported {
        output.extend(review.lines);
    }
}

fn scope(items: &[Item], output: &mut Vec<usize>, remaining: &mut usize, parent_shadowed: bool) {
    let Some(next) = remaining.checked_sub(1) else {
        return;
    };
    *remaining = next;
    let shadowed = parent_shadowed || scope_shadow(items);
    let imported = !shadowed
        && items.iter().any(|item| {
            matches!(item, Item::Use(item)
        if item.attrs.is_empty() && root_import(&item.tree, "reqwest", "Client"))
        });
    for item in items {
        match item {
            Item::Fn(function) if !shadowed => review_body(
                &function.sig,
                &function.attrs,
                &function.block,
                imported,
                output,
            ),
            Item::Impl(implementation)
                if !shadowed
                    && !is_test_item(&implementation.attrs)
                    && !generic_shadow(&implementation.generics) =>
            {
                for member in &implementation.items {
                    if let syn::ImplItem::Fn(method) = member {
                        review_body(&method.sig, &method.attrs, &method.block, imported, output);
                    }
                }
            }
            Item::Mod(module)
                if !is_test_item(&module.attrs)
                    && module.ident != "test"
                    && module.ident != "tests" =>
            {
                if let Some((_, contents)) = &module.content {
                    scope(contents, output, remaining, shadowed);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn scan(file: &File, lines: &[crate::source::SourceLine<'_>]) -> Vec<usize> {
    if is_test_item(&file.attrs)
        || !lines.iter().any(|line| line.syntax.contains("reqwest"))
        || !lines
            .iter()
            .any(|line| line.syntax.contains("unwrap_or_default"))
        || !lines.iter().any(|line| line.syntax.contains("builder"))
    {
        return Vec::new();
    }
    let mut output = Vec::new();
    scope(&file.items, &mut output, &mut 64, false);
    output
}
