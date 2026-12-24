//! Public Profiles presentation boundary with a reviewed type-preserving builder.
use super::super::imports;
use super::local_service::{method, path, returned_errors, statement_expr};
use super::{conditional_attributes, direct, endpoint, imported_names, ssr_block, unshadowed};
use std::collections::BTreeSet;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt};

#[derive(Default)]
struct Bindings {
    owner_imports: usize,
    competing: bool,
}

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.competing |= ["rustok_profiles", "ProfilePresentationService", "Err"]
            .iter()
            .any(|name| pat.ident == *name);
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut names = BTreeSet::new();
        if conditional_attributes(&item.attrs)
            || !imported_names(&item.tree, &mut names)
            || names.contains("rustok_profiles")
            || names.contains("Err")
        {
            self.competing = true;
        }
        if names.contains("ProfilePresentationService") {
            self.owner_imports += 1;
            self.competing |= !imports(
                &item.tree,
                &["rustok_profiles", "ProfilePresentationService"],
            );
        }
    }
}

fn presentation_result(call: &syn::ExprMethodCall) -> bool {
    if call.method != "get_profile_by_handle" || call.args.len() != 4 {
        return false;
    }
    let Some(taxonomy) = method(&call.receiver, "with_taxonomy_runtime", 1) else {
        return false;
    };
    let Some(social) = method(&taxonomy.receiver, "with_social_graph_runtime", 1) else {
        return false;
    };
    matches!(direct(&social.receiver), Some(Expr::Call(constructor))
        if constructor.args.len() == 2
            && path(&constructor.func, &["ProfilePresentationService", "for_audience"]))
}

pub(super) fn lines(file: &syn::File) -> Vec<usize> {
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if function.sig.ident != "profiles_storefront_profile_native"
            || !endpoint(function, false)
            || !unshadowed(function, &function.sig.ident, true)
        {
            continue;
        }
        let Some(block) = ssr_block(function) else {
            continue;
        };
        if !block.stmts.iter().any(|stmt| {
            matches!(stmt, Stmt::Item(Item::Use(item))
                if imports(&item.tree, &["rustok_profiles", "ProfilePresentationService"]))
        }) {
            continue;
        }
        let mut scope = Bindings::default();
        scope.visit_signature(&function.sig);
        scope.visit_block(block);
        if scope.competing || scope.owner_imports != 1 {
            continue;
        }
        for expr in block.stmts.iter().filter_map(statement_expr) {
            selected.extend(returned_errors(expr, presentation_result));
        }
    }
    selected.into_iter().collect()
}
