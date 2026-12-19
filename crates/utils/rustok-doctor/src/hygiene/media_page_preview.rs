//! Test-only replay of the Media active-blob count/page contract.
//! These shapes are owner-reviewed, not a generic SeaORM or SQL resolver.

use std::ops::Range;

use proc_macro2::TokenStream;
use syn::{Expr, ImplItem, Item, Pat, Stmt, Type, spanned::Spanned};

use crate::{dataflow::SourceMap, syntax};

const COUNT: &str = "let total = query.clone().count(&self.db).await?;";
const FETCH: &str = "let rows = query.find_also_related(BlobEntity).limit(limit).offset(offset).all(&self.db).await?;";
const RETURN: &str = r#"Ok((
    rows.into_iter()
        .filter_map(|(asset, blob)| blob.map(|blob| self.to_item(asset, blob)))
        .collect::<Result<Vec<_>>>()?,
    total,
))"#;
const EMPTY: &str = "if limit == 0 || offset >= total { return Ok((Vec::new(), total)); }";
const READY_ONLY: &str =
    "if public_images_only { query = query.filter(ready_image_filter(tenant_id)); }";
const SEARCH: &str = r#"if let Some(search) = filename_search.map(str::trim).filter(|term| !term.is_empty()) {
    query = query.filter(filename_search_condition(search)?);
}"#;
const ACTIVE_HELPER: &str = r#"{
    use sea_orm::sea_query::{Expr, Query};
    let mut active_blobs = Query::select()
        .column(BlobCol::Id)
        .from(BlobEntity)
        .and_where(BlobCol::TenantId.eq(tenant_id))
        .and_where(Expr::col((BlobEntity, BlobCol::AssetId)).equals((AssetEntity, AssetCol::Id)))
        .to_owned();
    if ready_images_only {
        active_blobs
            .and_where(BlobCol::State.eq(BlobState::Ready.as_str()))
            .and_where(BlobCol::MimeType.like("image/%"));
    }
    AssetCol::ActiveBlobId.in_subquery(active_blobs)
}"#;
const READY_HELPER: &str = r#"{
    use sea_orm::sea_query::{Expr, Query};
    let ready_images = Query::select()
        .column(BlobCol::Id)
        .from(BlobEntity)
        .and_where(BlobCol::TenantId.eq(tenant_id))
        .and_where(Expr::col((BlobEntity, BlobCol::AssetId)).equals((AssetEntity, AssetCol::Id)))
        .and_where(BlobCol::State.eq(BlobState::Ready.as_str()))
        .and_where(BlobCol::MimeType.like("image/%"))
        .to_owned();
    AssetCol::ActiveBlobId.in_subquery(ready_images)
}"#;

#[derive(Debug, PartialEq, Eq)]
enum Observation {
    Missing {
        count: Range<usize>,
        page: Range<usize>,
        drop: Range<usize>,
        ready_only_condition: bool,
    },
    Prequalified,
    Unassessed,
}

struct Model<'a> {
    source: &'a str,
    map: SourceMap<'a>,
    file: &'a syn::File,
}

fn tokens(value: &str) -> Option<String> {
    Some(value.parse::<TokenStream>().ok()?.to_string())
}

impl Model<'_> {
    fn matches(&self, node: &impl Spanned, expected: &str) -> bool {
        self.map
            .range(node.span())
            .and_then(|range| tokens(&self.source[range]))
            .zip(tokens(expected))
            .is_some_and(|(actual, expected)| actual == expected)
    }

    fn known_helper(&self, name: &str, args: &str, body: &str) -> bool {
        let mut helpers = self.file.items.iter().filter_map(|item| match item {
            Item::Fn(item) if item.sig.ident == name => Some(item),
            _ => None,
        });
        helpers.next().is_some_and(|helper| {
            helpers.next().is_none()
                && helper.attrs.is_empty()
                && self.matches(&helper.sig, args)
                && self.matches(&helper.block, body)
        })
    }

    fn base(&self, init: &Expr) -> Option<bool> {
        let mut base = init;
        let mut guarded = false;
        let mut tenant = false;
        let mut active = false;
        while let Expr::MethodCall(call) = base {
            if !call.attrs.is_empty() || call.turbofish.is_some() || call.args.len() != 1 {
                return None;
            }
            let arg = call.args.first()?;
            match call.method.to_string().as_str() {
                "filter" => {
                    if self.matches(arg, "AssetCol::TenantId.eq(tenant_id)") {
                        tenant = true;
                    } else if self.matches(
                        arg,
                        "AssetCol::LifecycleState.eq(AssetState::Active.as_str())",
                    ) {
                        active = true;
                    } else if self.matches(arg, "AssetCol::OwnerModule.eq(normalized)") {
                        // Narrows module scope; this is not active-blob eligibility.
                    } else if self.matches(arg, "active_blob_filter(tenant_id, public_images_only)")
                        || self.matches(arg, "active_blob_filter(tenant_id, false)")
                    {
                        if !self.known_helper("active_blob_filter",
                            "fn active_blob_filter(tenant_id: Uuid, ready_images_only: bool) -> sea_orm::sea_query::SimpleExpr",
                            ACTIVE_HELPER,
                        ) {
                            return None;
                        }
                        guarded = true;
                    } else {
                        return None;
                    }
                }
                "order_by_desc"
                    if self.matches(arg, "AssetCol::CreatedAt")
                        || self.matches(arg, "AssetCol::Id") => {}
                _ => return None,
            }
            base = &call.receiver;
        }
        (tenant && active && self.matches(base, "AssetEntity::find()")).then_some(guarded)
    }
}

fn query_init(stmt: &Stmt) -> Option<&Expr> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(binding) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (binding.ident == "query"
        && binding.attrs.is_empty()
        && binding.by_ref.is_none()
        && binding.subpat.is_none()
        && local.attrs.is_empty()
        && init.diverge.is_none())
    .then_some(&*init.expr)
}

fn observe(source: &str, method: &str) -> Result<Observation, &'static str> {
    use Observation::*;
    if !matches!(method, "list_with_filters" | "list_by_module") {
        return Ok(Unassessed);
    }
    let file = syn::parse_file(source).map_err(|_| "source parse failed")?;
    let model = Model {
        source,
        map: SourceMap::new(source, &file).ok_or("source map missing")?,
        file: &file,
    };
    let mut methods = file.items.iter().filter_map(|item| match item {
        Item::Impl(item) if item.trait_.is_none() && item.attrs.is_empty()
            && matches!(&*item.self_ty, Type::Path(owner) if owner.qself.is_none() && owner.path.is_ident("MediaService")) => Some(&item.items),
        _ => None,
    }).flatten().filter_map(|item| match item {
        ImplItem::Fn(item) if item.sig.ident == method => Some(item),
        _ => None,
    });
    let Some(method) = methods.next() else {
        return Ok(Unassessed);
    };
    if methods.next().is_some()
        || syntax::conditional_attributes(&method.attrs)
        || syntax::is_test_item(&method.attrs)
        || syntax::conditional_attributes(&file.attrs)
    {
        return Ok(Unassessed);
    }

    let body = &method.block.stmts;
    let [before @ .., page, output] = body.as_slice() else {
        return Ok(Unassessed);
    };
    if !model.matches(page, FETCH) || !model.matches(output, RETURN) {
        return Ok(Unassessed);
    }
    let (count, setup) = match before {
        [setup @ .., count, empty] if model.matches(empty, EMPTY) => (count, setup),
        [setup @ .., count] => (count, setup),
        _ => return Ok(Unassessed),
    };
    if !model.matches(count, COUNT) {
        return Ok(Unassessed);
    }
    let mut starts = setup
        .iter()
        .enumerate()
        .filter_map(|(i, stmt)| query_init(stmt).map(|expr| (i, expr)));
    let Some((index, init)) = starts.next() else {
        return Ok(Unassessed);
    };
    if starts.next().is_some() || setup.iter().any(|stmt| matches!(stmt, Stmt::Item(_))) {
        return Ok(Unassessed);
    }
    let Some(guarded) = model.base(init) else {
        return Ok(Unassessed);
    };
    let mut ready_only_condition = false;
    for stmt in &setup[index + 1..] {
        if model.matches(stmt, READY_ONLY)
            && model.known_helper(
                "ready_image_filter",
                "fn ready_image_filter(tenant_id: Uuid) -> sea_orm::sea_query::SimpleExpr",
                READY_HELPER,
            )
        {
            ready_only_condition = true;
        } else if !model.matches(stmt, SEARCH) {
            return Ok(Unassessed);
        }
    }
    if guarded {
        return Ok(Prequalified);
    }

    // The exact return above pins this filter_map to the fetched rows, rather
    // than to an unrelated enrichment list in the same owner.
    struct Drop(Option<proc_macro2::Span>);
    impl<'ast> syn::visit::Visit<'ast> for Drop {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "filter_map" {
                self.0 = Some(call.method.span());
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut drop = Drop(None);
    syn::visit::Visit::visit_stmt(&mut drop, output);
    Ok(Missing {
        count: model.map.range(count.span()).ok_or("count range missing")?,
        page: model.map.range(page.span()).ok_or("page range missing")?,
        drop: drop
            .0
            .and_then(|span| model.map.range(span))
            .ok_or("row drop range missing")?,
        ready_only_condition,
    })
}

mod cases;
