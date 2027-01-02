use async_trait::async_trait;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use std::collections::BTreeMap;
use uuid::Uuid;

use rustok_seo_targets::{
    ProductCategorySeoCopy, ProductCategorySeoCopyReader, ProductCategorySeoImageReader,
    SeoBulkSummaryPage, SeoBulkSummaryRecord, SeoLoadedTargetRecord, SeoRouteMatchRecord,
    SeoSitemapCandidateRecord, SeoTargetAlternateRoute, SeoTargetBulkPageRequest,
    SeoTargetCapabilities, SeoTargetError, SeoTargetLoadRequest, SeoTargetLoadScope,
    SeoTargetOpenGraphRecord, SeoTargetProvider, SeoTargetResult as AnyResult,
    SeoTargetRouteResolveRequest, SeoTargetRuntimeContext, SeoTargetSitemapRequest, SeoTargetSlug,
    SeoTemplateFieldMap, builtin_slug, populate_image_template_fields, schema,
};

use crate::TaxonomyScopeType;
use crate::dto::TaxonomyTermKind;
use crate::entities::{taxonomy_term, taxonomy_term_route_key, taxonomy_term_translation};
use crate::module_term_lookup::resolve_locale_candidates;
use crate::normalize_term_locale;
use crate::owner_category_read::TaxonomyOwnerCategoryReader;

#[derive(Clone, Default)]
pub struct TaxonomyCategorySeoTargetProvider;

#[async_trait]
impl SeoTargetProvider for TaxonomyCategorySeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // INVARIANT: Static builtin category SEO target slug constant is well-formed.
        SeoTargetSlug::new(builtin_slug::CATEGORY)
            .expect("builtin category SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Category"
    }

    fn owner_module_slug(&self) -> &'static str {
        "taxonomy"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        let publication = if matches!(request.scope, SeoTargetLoadScope::PublicRoute) {
            match runtime.route_publication(request.tenant_id, request.channel_slug, request.locale)
            {
                rustok_seo_targets::SeoRoutePublication::Independent => None,
                rustok_seo_targets::SeoRoutePublication::Selected(policy) => Some(policy),
                rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
            }
        } else {
            None
        };
        let terms = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(request.tenant_id))
            .filter(taxonomy_term::Column::Id.eq(request.target_id))
            .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category))
            .all(&runtime.db)
            .await
            .map_err(SeoTargetError::provider)?;

        let Some(term) = terms.into_iter().next() else {
            return Ok(None);
        };

        let categories = TaxonomyOwnerCategoryReader::load_scoped_categories_in_with_publication(
            &runtime.db,
            request.tenant_id,
            term.scope_type,
            Some(term.scope_value.as_str()),
            Some(&[request.target_id]),
            request.locale,
            Some(request.default_locale),
            publication,
        )
        .await
        .map_err(SeoTargetError::provider)?;

        let Some(category) = categories.into_iter().next() else {
            return Ok(None);
        };

        let is_product = category.scope_type == TaxonomyScopeType::Module
            && category.scope_value.as_deref() == Some("product");
        let copy = if is_product {
            let reader = runtime
                .runtime_extensions
                .get::<std::sync::Arc<dyn ProductCategorySeoCopyReader>>()
                .ok_or_else(|| {
                    SeoTargetError::provider("Product Category SEO reader is unavailable")
                })?;
            reader
                .read_copy(
                    runtime,
                    request.tenant_id,
                    category.id,
                    &category.effective_locale,
                )
                .await?
        } else {
            ProductCategorySeoCopy::default()
        };
        let (title, description) =
            category_metadata(&category.name, category.description.as_deref(), copy);
        let route = format!("/categories/{}", category.slug);

        // Load all localized slugs to provide exact hreflang alternate routes
        let all_translations = taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(request.tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.eq(category.id))
            .all(&runtime.db)
            .await
            .map_err(SeoTargetError::provider)?;

        let alternates = if !all_translations.is_empty() {
            all_translations
                .into_iter()
                .filter(|translation| {
                    publication.is_none_or(|policy| policy.admits(&translation.locale))
                })
                .map(|translation| SeoTargetAlternateRoute {
                    locale: translation.locale,
                    route: format!("/categories/{}", translation.slug),
                })
                .collect()
        } else {
            category
                .available_locales
                .iter()
                .map(|locale| SeoTargetAlternateRoute {
                    locale: locale.clone(),
                    route: route.clone(),
                })
                .collect()
        };

        let mut template_fields = SeoTemplateFieldMap::default();
        template_fields.insert("title", title.as_str());
        template_fields.insert("slug", category.slug.as_str());
        template_fields.insert("canonical_key", category.canonical_key.as_str());
        if let Some(description) = description.as_deref() {
            template_fields.insert("description", description);
        }
        template_fields.insert("route", route.as_str());
        template_fields.insert("locale", category.effective_locale.as_str());

        let image = if is_product {
            match runtime
                .runtime_extensions
                .get::<std::sync::Arc<dyn ProductCategorySeoImageReader>>()
            {
                Some(reader) => {
                    reader
                        .read_public_image(
                            runtime,
                            request,
                            &category.effective_locale,
                            category.cover_media_id.map(|id| id.into_uuid()),
                            category.image_media_id.map(|id| id.into_uuid()),
                        )
                        .await
                }
                None => None,
            }
        } else {
            None
        };
        let images = image.iter().cloned().collect::<Vec<_>>();
        if is_product {
            populate_image_template_fields(&mut template_fields, &images);
        }

        let open_graph = SeoTargetOpenGraphRecord {
            title: Some(title.clone()),
            description: description.clone(),
            kind: Some("website".to_string()),
            site_name: None,
            url: Some(route.clone()),
            locale: Some(category.effective_locale.clone()),
            images,
        };

        let structured_data = schema::collection_page_with_image(
            category.name.as_str(),
            category.description.as_deref(),
            image.as_ref(),
            category.effective_locale.as_str(),
        );

        Ok(Some(SeoLoadedTargetRecord {
            target_kind: self.slug(),
            target_id: category.id,
            requested_locale: Some(request.locale.to_string()),
            effective_locale: category.effective_locale,
            title,
            description,
            canonical_route: route,
            alternates,
            open_graph,
            structured_data,
            fallback_source: "taxonomy".to_string(),
            template_fields,
        }))
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(slug) = category_route_slug(request.route) else {
            return Ok(None);
        };
        let publication = match runtime.route_publication(
            request.tenant_id,
            request.channel_slug,
            request.locale,
        ) {
            rustok_seo_targets::SeoRoutePublication::Independent => None,
            rustok_seo_targets::SeoRoutePublication::Selected(policy) => Some(policy),
            rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
        };
        let matched = resolve_category_seo_route(
            &runtime.db,
            request.tenant_id,
            request.locale,
            request.default_locale,
            slug,
            publication,
        )
        .await?;
        Ok(matched.map(|target_id| SeoRouteMatchRecord {
            target_kind: self.slug(),
            target_id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let after = request
            .after
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| SeoTargetError::provider("invalid taxonomy SEO bulk cursor"))?;
        let limit = request.limit.max(1);
        let mut query = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(request.tenant_id))
            .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category));
        if let Some(after) = after {
            query = query.filter(taxonomy_term::Column::Id.gt(after));
        }
        let mut terms = query
            .order_by_asc(taxonomy_term::Column::Id)
            .limit(limit + 1)
            .all(&runtime.db)
            .await
            .map_err(SeoTargetError::provider)?;
        let has_next_page = terms.len() as u64 > limit;
        terms.truncate(limit as usize);
        let next_cursor = if has_next_page {
            terms.last().map(|term| term.id.to_string())
        } else {
            None
        };

        let mut terms_by_scope: BTreeMap<(TaxonomyScopeType, String), Vec<Uuid>> = BTreeMap::new();
        for term in terms {
            terms_by_scope
                .entry((term.scope_type, term.scope_value))
                .or_default()
                .push(term.id);
        }

        let mut summaries = Vec::new();
        for ((scope_type, scope_value), ids) in terms_by_scope {
            let categories = TaxonomyOwnerCategoryReader::load_scoped_categories_in(
                &runtime.db,
                request.tenant_id,
                scope_type,
                Some(scope_value.as_str()),
                Some(ids.as_slice()),
                request.locale,
                Some(request.default_locale),
            )
            .await
            .map_err(SeoTargetError::provider)?;

            for category in categories {
                summaries.push(SeoBulkSummaryRecord {
                    target_kind: self.slug(),
                    target_id: category.id,
                    effective_locale: category.effective_locale,
                    label: category.name,
                    route: format!("/categories/{}", category.slug),
                });
            }
        }

        Ok(SeoBulkSummaryPage {
            items: summaries,
            next_cursor,
        })
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        let terms = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(request.tenant_id()))
            .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category))
            .order_by_asc(taxonomy_term::Column::CanonicalKey)
            .all(&runtime.db)
            .await
            .map_err(SeoTargetError::provider)?;

        let term_ids: Vec<Uuid> = terms.iter().map(|term| term.id).collect();
        if request.publication().is_some() {
            let mut candidates = Vec::new();
            for ids in term_ids.chunks(100) {
                candidates.extend(request.materialize_selected(self, runtime, ids).await?);
            }
            return Ok(candidates);
        }
        let all_translations = if !term_ids.is_empty() {
            taxonomy_term_translation::Entity::find()
                .filter(taxonomy_term_translation::Column::TenantId.eq(request.tenant_id()))
                .filter(taxonomy_term_translation::Column::TermId.is_in(term_ids))
                .all(&runtime.db)
                .await?
        } else {
            Vec::new()
        };

        let mut translations_by_term: BTreeMap<Uuid, Vec<taxonomy_term_translation::Model>> =
            BTreeMap::new();
        for translation in all_translations {
            translations_by_term
                .entry(translation.term_id)
                .or_default()
                .push(translation);
        }

        let mut terms_by_scope: BTreeMap<(TaxonomyScopeType, String), Vec<Uuid>> = BTreeMap::new();
        for term in terms {
            terms_by_scope
                .entry((term.scope_type, term.scope_value))
                .or_default()
                .push(term.id);
        }

        let mut candidates = Vec::new();
        for ((scope_type, scope_value), ids) in terms_by_scope {
            let categories = TaxonomyOwnerCategoryReader::load_scoped_categories_in(
                &runtime.db,
                request.tenant_id(),
                scope_type,
                Some(scope_value.as_str()),
                Some(ids.as_slice()),
                request.default_locale(),
                Some(request.default_locale()),
            )
            .await
            .map_err(SeoTargetError::provider)?;

            for category in categories {
                let route = format!("/categories/{}", category.slug);
                let alternates = if let Some(trans_list) = translations_by_term.get(&category.id) {
                    trans_list
                        .iter()
                        .map(|trans| SeoTargetAlternateRoute {
                            locale: trans.locale.clone(),
                            route: format!("/categories/{}", trans.slug),
                        })
                        .collect()
                } else {
                    category
                        .available_locales
                        .iter()
                        .map(|locale| SeoTargetAlternateRoute {
                            locale: locale.clone(),
                            route: route.clone(),
                        })
                        .collect()
                };

                candidates.push(SeoSitemapCandidateRecord {
                    target_kind: self.slug(),
                    target_id: category.id,
                    locale: category.effective_locale,
                    route,
                    images: Vec::new(),
                    alternates,
                });
            }
        }

        Ok(candidates)
    }
}

/// Only claim this provider's existing Category path family, not arbitrary
/// one-segment storefront routes. Query strings and fragments are not route keys.
fn category_route_slug(route: &str) -> Option<&str> {
    let path = route.trim().split(['?', '#']).next()?;
    let path = path.strip_prefix('/').unwrap_or(path);
    let slug = path
        .strip_prefix("categories/")
        .or_else(|| path.strip_prefix("category/"))?
        .trim_end_matches('/');
    (!slug.is_empty() && !slug.contains('/')).then_some(slug)
}

/// The generic Category URL has no module-scope discriminator. Resolve within
/// each locale in priority order and refuse ambiguous ownership instead of
/// selecting a random category or falling through to another locale.
async fn resolve_category_seo_route(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    locale: &str,
    default_locale: &str,
    slug: &str,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> AnyResult<Option<Uuid>> {
    let locale = normalize_term_locale(locale)
        .ok_or_else(|| SeoTargetError::provider("invalid Category SEO route locale"))?;
    let default_locale = normalize_term_locale(default_locale)
        .ok_or_else(|| SeoTargetError::provider("invalid Category SEO default locale"))?;
    let candidates = match publication {
        Some(policy) => policy.exact_candidates(&locale),
        None => resolve_locale_candidates(&locale, Some(&default_locale)),
    };
    for candidate in candidates {
        let rows = taxonomy_term_route_key::Entity::find()
            .filter(taxonomy_term_route_key::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_route_key::Column::Kind.eq(TaxonomyTermKind::Category))
            .filter(taxonomy_term_route_key::Column::Locale.eq(candidate))
            .filter(taxonomy_term_route_key::Column::RouteKey.eq(slug))
            .limit(2)
            .all(db)
            .await
            .map_err(SeoTargetError::provider)?;
        match rows.as_slice() {
            [] => continue,
            [row] => return Ok(Some(row.term_id)),
            _ => return Ok(None),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod category_route_tests {
    use super::*;

    #[test]
    fn route_parser_claims_only_category_paths() {
        for path in [
            "/categories/shoes",
            "category/shoes/",
            "/categories/shoes?q=1#top",
            "/categories/shoes#top",
        ] {
            assert_eq!(category_route_slug(path), Some("shoes"));
        }
        for path in [
            "shoes",
            "/shoes",
            "/products/shoes",
            "/categories/",
            "/categories/a/b",
            "/",
        ] {
            assert_eq!(category_route_slug(path), None);
        }
    }

    #[tokio::test]
    async fn registry_resolution_is_locale_and_tenant_scoped_and_refuses_scope_collision() {
        use rustok_core::MigrationSource;
        use rustok_test_utils::db::setup_test_db;
        use sea_orm::TransactionTrait;
        use sea_orm_migration::prelude::SchemaManager;

        let db = setup_test_db().await;
        let manager = SchemaManager::new(&db);
        for migration in crate::TaxonomyModule.migrations() {
            migration.up(&manager).await.expect("taxonomy migration");
        }
        let tenant = Uuid::new_v4();
        let en = Uuid::new_v4();
        let fr = Uuid::new_v4();
        let txn = db.begin().await.expect("transaction");
        for (id, scope, locale, key, aliases, position) in [
            (
                en,
                "product",
                "en",
                "english",
                vec!["old-shoes".to_string()],
                0,
            ),
            (fr, "product", "fr", "french", vec![], 1),
        ] {
            crate::sync_module_category_in_tx(
                &txn,
                tenant,
                crate::SyncModuleCategoryInput {
                    category_id: id,
                    module_scope: scope.to_string(),
                    canonical_key: key.to_string(),
                    locale: locale.to_string(),
                    name: key.to_string(),
                    slug: "shoes".to_string(),
                    aliases,
                    description: None,
                    parent_id: None,
                    position,
                    icon_key: None,
                    color: None,
                },
            )
            .await
            .expect("category sync");
        }
        txn.commit().await.expect("commit");
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "fr", "en", "shoes", None)
                .await
                .unwrap(),
            Some(fr)
        );
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "de", "en", "shoes", None)
                .await
                .unwrap(),
            Some(en)
        );
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "en", "en", "old-shoes", None)
                .await
                .unwrap(),
            Some(en)
        );
        assert_eq!(
            resolve_category_seo_route(&db, Uuid::new_v4(), "en", "en", "shoes", None)
                .await
                .unwrap(),
            None
        );

        let scope = rustok_api::ChannelPublicationScope {
            tenant_id: tenant,
            channel_id: Uuid::new_v4(),
            slug: "web".into(),
            revision: 1,
        };
        let tag = |s| rustok_api::RuntimeLocale::new(s).unwrap();
        let policy = rustok_api::SiteLocaleAdmission::new(["fr-CA", "fr", "ru"], "ru".into())
            .with_channel_policy(scope, [(tag("fr-CA"), tag("fr"))].into_iter().collect())
            .unwrap();
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "fr-CA", "en", "shoes", Some(&policy))
                .await
                .unwrap(),
            Some(fr)
        );
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "fr-CA", "en", "old-shoes", Some(&policy))
                .await
                .unwrap(),
            None
        );
        let selected = TaxonomyOwnerCategoryReader::load_scoped_categories_in_with_publication(
            &db,
            tenant,
            TaxonomyScopeType::Module,
            Some("product"),
            Some(&[en, fr]),
            "fr-CA",
            Some("en"),
            Some(&policy),
        )
        .await
        .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, fr);
        assert_eq!(selected[0].effective_locale, "fr");
        assert_eq!(selected[0].available_locales, ["fr"]);

        let txn = db.begin().await.expect("transaction");
        crate::sync_module_category_in_tx(
            &txn,
            tenant,
            crate::SyncModuleCategoryInput {
                category_id: Uuid::new_v4(),
                module_scope: "blog".to_string(),
                canonical_key: "blog-shoes".to_string(),
                locale: "en".to_string(),
                name: "Blog shoes".to_string(),
                slug: "shoes".to_string(),
                aliases: vec![],
                description: None,
                parent_id: None,
                position: 0,
                icon_key: None,
                color: None,
            },
        )
        .await
        .expect("second scope category");
        txn.commit().await.expect("commit");
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "en", "fr", "shoes", None)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            resolve_category_seo_route(&db, tenant, "fr", "en", "shoes", None)
                .await
                .unwrap(),
            Some(fr)
        );
    }
}

fn category_metadata(
    name: &str,
    description: Option<&str>,
    copy: ProductCategorySeoCopy,
) -> (String, Option<String>) {
    let title = copy
        .meta_title
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| name.to_owned());
    let description = copy
        .meta_description
        .filter(|value| !value.trim().is_empty())
        .or_else(|| description.map(str::to_owned));
    (title, description)
}

#[cfg(test)]
mod category_metadata_tests {
    use super::*;

    #[test]
    fn product_copy_overrides_each_fallback_field_independently() {
        let result = category_metadata(
            "Shoes",
            Some("Catalog copy"),
            ProductCategorySeoCopy {
                meta_title: Some("Buy shoes".into()),
                meta_description: None,
            },
        );
        assert_eq!(result, ("Buy shoes".into(), Some("Catalog copy".into())));
        let result = category_metadata(
            "Shoes",
            Some("Catalog copy"),
            ProductCategorySeoCopy {
                meta_title: Some("   ".into()),
                meta_description: Some("SEO copy".into()),
            },
        );
        assert_eq!(result, ("Shoes".into(), Some("SEO copy".into())));
        assert_eq!(
            category_metadata("Shoes", None, ProductCategorySeoCopy::default()),
            ("Shoes".into(), None),
        );
    }
}
