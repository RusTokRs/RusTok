pub mod admin_catalog_graphql;
pub mod admin_catalog_native;
pub(crate) mod attribute_lifecycle;
#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
mod attribute_lifecycle_graphql;
#[cfg(any(feature = "ssr", feature = "hydrate"))]
mod attribute_lifecycle_native;
pub(crate) mod category_image;
pub mod category_image_native;
pub mod graphql_adapter;
pub mod graphql_error_safety;
pub mod graphql_fallback_mutation_error_safety;
pub mod graphql_fallback_mutations;
pub mod native_server_adapter;
pub mod product_lifecycle_graphql;
pub mod retry;

pub(crate) mod peer_write;
pub(crate) mod variant_axes;
#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
mod variant_axes_graphql;
#[cfg(any(feature = "ssr", feature = "hydrate"))]
mod variant_axes_native;
pub(crate) mod variant_create;
#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
mod variant_create_graphql;
#[cfg(any(feature = "ssr", feature = "hydrate"))]
mod variant_create_native;
pub(crate) mod write_journal;

pub(crate) mod catalog_write;
pub(crate) mod document_write;
pub(crate) mod media_write;

use crate::model::{
    BindCategoryAttributeDraft, BindSchemaAttributeDraft, CatalogCategoryDraft,
    CatalogCategoryList, CategoryAttributeGroupDraft, ProductAdminBootstrap, ProductAttributeDraft,
    ProductAttributeList, ProductAttributeOptionDraft, ProductAttributeSchemaDraft,
    ProductAttributeSchemaGroupDraft, ProductAttributeSchemaList, ProductAttributeValueItem,
    ProductAttributeValuePatchDraft, ProductCatalogSearchOptions, ProductDetail, ProductDraft,
    ProductEffectiveForm, ProductList, ProductPricingDetail, SetCategorySchemaModeDraft,
    ShippingProfileList,
};
use crate::schema_retry_identity::{
    ProductAdminSchemaOperation, run_keyed_schema_write, schema_intent, schema_slot,
};
use graphql_adapter::ApiError;

#[cfg(any(feature = "ssr", feature = "hydrate"))]
fn map_native_server_error(error: native_server_adapter::ApiError) -> ApiError {
    ApiError::Graphql(error.to_string())
}

pub(crate) async fn fetch_bootstrap(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ProductAdminBootstrap, ApiError> {
    graphql_adapter::fetch_bootstrap(token, tenant_slug).await
}

pub(crate) async fn fetch_products(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: Option<String>,
    search: Option<String>,
    status: Option<String>,
) -> Result<ProductList, ApiError> {
    graphql_adapter::fetch_products(token, tenant_slug, tenant_id, locale, search, status).await
}

pub(crate) async fn fetch_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    locale: Option<String>,
) -> Result<Option<ProductDetail>, ApiError> {
    graphql_adapter::fetch_product(token, tenant_slug, tenant_id, id, locale).await
}

pub(crate) async fn fetch_product_pricing(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    locale: Option<String>,
    currency_code: Option<String>,
) -> Result<Option<ProductPricingDetail>, ApiError> {
    graphql_adapter::fetch_product_pricing(token, tenant_slug, tenant_id, id, locale, currency_code)
        .await
}

pub(crate) async fn fetch_shipping_profiles(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
) -> Result<ShippingProfileList, ApiError> {
    graphql_adapter::fetch_shipping_profiles(token, tenant_slug, tenant_id).await
}

pub(crate) async fn fetch_product_attributes(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<ProductAttributeList, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_product_attributes(tenant_id, locale)
            .await
            .map_err(map_native_server_error)
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        graphql_adapter::fetch_product_attributes(token, tenant_slug, tenant_id, locale).await
    }
}

pub(crate) async fn fetch_catalog_categories(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<CatalogCategoryList, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_catalog_categories(tenant_id, locale)
            .await
            .map_err(map_native_server_error)
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        graphql_adapter::fetch_catalog_categories(token, tenant_slug, tenant_id, locale).await
    }
}

#[cfg(any(not(any(feature = "ssr", feature = "hydrate")), test))]
fn structural_category_options(
    categories: impl IntoIterator<Item = crate::model::CatalogCategorySummary>,
) -> Vec<crate::model::ProductCatalogSearchOption> {
    categories
        .into_iter()
        .filter(|category| category.kind.eq_ignore_ascii_case("structural"))
        .map(|category| crate::model::ProductCatalogSearchOption {
            value: category.id,
            label: first_non_empty([category.path, category.name, category.code]),
        })
        .collect()
}

#[cfg(any(not(any(feature = "ssr", feature = "hydrate")), test))]
fn filterable_attribute_options(
    attributes: impl IntoIterator<Item = crate::model::ProductAttributeSummary>,
) -> Vec<crate::model::ProductCatalogSearchOption> {
    attributes
        .into_iter()
        .filter(|attribute| {
            attribute.is_filterable && matches!(attribute.scope.as_str(), "product" | "both")
        })
        .map(|attribute| {
            let label = first_non_empty([attribute.label, attribute.code.clone()]);
            crate::model::ProductCatalogSearchOption {
                value: attribute.code.clone(),
                label: format!("{label} ({})", attribute.code),
            }
        })
        .collect()
}

pub(crate) async fn fetch_catalog_search_options(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<ProductCatalogSearchOptions, String> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        // The selected native transport is authoritative. A server-function
        // failure must remain visible instead of silently switching protocols.
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_catalog_search_options(locale)
            .await
            .map_err(|error| error.to_string())
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        let bootstrap = graphql_adapter::fetch_bootstrap(token.clone(), tenant_slug.clone())
            .await
            .map_err(|err| err.to_string())?;
        let tenant_id = bootstrap.current_tenant.id;
        let categories = graphql_adapter::fetch_catalog_categories(
            token.clone(),
            tenant_slug.clone(),
            tenant_id.clone(),
            locale.clone(),
        )
        .await
        .map_err(|err| err.to_string())?;
        let attributes =
            graphql_adapter::fetch_product_attributes(token, tenant_slug, tenant_id, locale)
                .await
                .map_err(|err| err.to_string())?;

        Ok(ProductCatalogSearchOptions {
            category_options: structural_category_options(categories.items),
            attribute_options: filterable_attribute_options(attributes.items),
        })
    }
}

#[cfg(any(not(any(feature = "ssr", feature = "hydrate")), test))]
fn first_non_empty(values: impl IntoIterator<Item = String>) -> String {
    values
        .into_iter()
        .find(|value| !value.trim().is_empty())
        .unwrap_or_default()
}

pub(crate) async fn fetch_attribute_schemas(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<ProductAttributeSchemaList, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_attribute_schemas(tenant_id, locale)
            .await
            .map_err(map_native_server_error)
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        graphql_adapter::fetch_attribute_schemas(token, tenant_slug, tenant_id, locale).await
    }
}

pub(crate) async fn fetch_effective_product_form(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    product_id: Option<String>,
    category_id: Option<String>,
    locale: String,
) -> Result<Option<ProductEffectiveForm>, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_effective_product_form(
            tenant_id,
            product_id,
            category_id,
            locale,
        )
        .await
        .map_err(map_native_server_error)
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        graphql_adapter::fetch_effective_product_form(
            token,
            tenant_slug,
            tenant_id,
            product_id,
            category_id,
            locale,
        )
        .await
    }
}

pub(crate) async fn fetch_product_attribute_values(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    product_id: String,
    locale: String,
) -> Result<Vec<ProductAttributeValueItem>, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::fetch_product_attribute_values(tenant_id, product_id, locale)
            .await
            .map_err(map_native_server_error)
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        graphql_adapter::fetch_product_attribute_values(
            token,
            tenant_slug,
            tenant_id,
            product_id,
            locale,
        )
        .await
    }
}

pub(crate) async fn create_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    draft: ProductDraft,
) -> Result<ProductDetail, ApiError> {
    retry::create_product(token, tenant_slug, tenant_id, user_id, draft).await
}

pub(crate) async fn create_product_attribute(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: ProductAttributeDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateAttribute;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_product_attribute(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_product_attribute(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn create_product_attribute_option(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: ProductAttributeOptionDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateAttributeOption;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_product_attribute_option(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_product_attribute_option(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

/// Editor dispatch takes the exact caller key and selects one transport before
/// sending; a lost response is not a reason to switch transports.
pub(crate) async fn create_editor_shared_axis_option(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
    draft: ProductAttributeOptionDraft,
    key: String,
) -> Result<bool, ApiError> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        native_server_adapter::create_product_attribute_option(tenant_id, locale, draft, key)
            .await
            .map_err(map_native_server_error)
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        let _ = tenant_id;
        graphql_adapter::create_product_attribute_option(token, tenant_slug, locale, draft, key)
            .await
    }
}

pub(crate) async fn create_catalog_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: CatalogCategoryDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateCategory;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_catalog_category(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_catalog_category(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn create_attribute_schema(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: ProductAttributeSchemaDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateSchema;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_attribute_schema(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_attribute_schema(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn set_category_schema_mode(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    draft: SetCategorySchemaModeDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::SetCategorySchemaMode;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(operation, &tenant_id, &user_id, None, &draft);
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::set_category_schema_mode(
            tenant_id.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::set_category_schema_mode(
                    token,
                    tenant_slug,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn create_product_attribute_schema_group(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: ProductAttributeSchemaGroupDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateSchemaGroup;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_product_attribute_schema_group(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_product_attribute_schema_group(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn create_category_attribute_group(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    locale: String,
    draft: CategoryAttributeGroupDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::CreateCategoryGroup;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &draft,
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::create_category_attribute_group(
            tenant_id.clone(),
            locale.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::create_category_attribute_group(
                    token,
                    tenant_slug,
                    locale,
                    draft,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn bind_schema_attribute(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    draft: BindSchemaAttributeDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::BindSchemaAttribute;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(operation, &tenant_id, &user_id, None, &draft);
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::bind_schema_attribute(
            tenant_id.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::bind_schema_attribute(token, tenant_slug, draft, idempotency_key)
                    .await
            }
        }
    })
    .await
}

pub(crate) async fn bind_category_attribute(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    draft: BindCategoryAttributeDraft,
) -> Result<bool, ApiError> {
    let operation = ProductAdminSchemaOperation::BindCategoryAttribute;
    let slot = schema_slot(operation, &tenant_id, &user_id, None);
    let intent = schema_intent(operation, &tenant_id, &user_id, None, &draft);
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::bind_category_attribute(
            tenant_id.clone(),
            draft.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::bind_category_attribute(token, tenant_slug, draft, idempotency_key)
                    .await
            }
        }
    })
    .await
}

#[expect(
    dead_code,
    reason = "Product attribute values transport pending UI editor panel integration"
)]
pub(crate) async fn save_product_attribute_values(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    product_id: String,
    locale: String,
    patches: Vec<ProductAttributeValuePatchDraft>,
) -> Result<Vec<ProductAttributeValueItem>, ApiError> {
    let operation = ProductAdminSchemaOperation::SaveAttributeValues;
    let slot = schema_slot(operation, &tenant_id, &user_id, Some(product_id.as_str()));
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &(&product_id, &patches),
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::save_product_attribute_values(
            tenant_id.clone(),
            product_id.clone(),
            locale.clone(),
            patches.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::save_product_attribute_values(
                    token,
                    tenant_slug,
                    product_id,
                    locale,
                    patches,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn clear_detached_product_attribute_values(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    product_id: String,
    locale: String,
    attribute_ids: Vec<String>,
) -> Result<Vec<ProductAttributeValueItem>, ApiError> {
    let operation = ProductAdminSchemaOperation::ClearDetachedAttributeValues;
    let slot = schema_slot(operation, &tenant_id, &user_id, Some(product_id.as_str()));
    let intent = schema_intent(
        operation,
        &tenant_id,
        &user_id,
        Some(locale.as_str()),
        &(&product_id, &attribute_ids),
    );
    run_keyed_schema_write(slot, operation, intent, move |idempotency_key| async move {
        match native_server_adapter::clear_detached_product_attribute_values(
            tenant_id.clone(),
            product_id.clone(),
            locale.clone(),
            attribute_ids.clone(),
            idempotency_key.clone(),
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(_) => {
                graphql_adapter::clear_detached_product_attribute_values(
                    token,
                    tenant_slug,
                    product_id,
                    locale,
                    attribute_ids,
                    idempotency_key,
                )
                .await
            }
        }
    })
    .await
}

pub(crate) async fn update_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
    draft: ProductDraft,
) -> Result<ProductDetail, ApiError> {
    retry::update_product(token, tenant_slug, tenant_id, user_id, id, draft).await
}

pub(crate) async fn change_product_status(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
    status: &str,
) -> Result<ProductDetail, ApiError> {
    retry::change_product_status(token, tenant_slug, tenant_id, user_id, id, status).await
}

pub(crate) async fn delete_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
) -> Result<bool, ApiError> {
    retry::delete_product(token, tenant_slug, tenant_id, user_id, id).await
}

#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
async fn authenticated_write_scope_matches(
    token: Option<String>,
    tenant_slug: Option<String>,
    scope: &crate::core::write_journal::ProductWriteScope,
) -> bool {
    authenticated_actor_scope_matches(token, tenant_slug, &scope.tenant_id, &scope.actor_id).await
}

#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
async fn authenticated_actor_scope_matches(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: &str,
    actor_id: &str,
) -> bool {
    match graphql_adapter::fetch_bootstrap(token, tenant_slug).await {
        Ok(bootstrap) => bootstrap.current_tenant.id == tenant_id && bootstrap.me.id == actor_id,
        Err(_) => {
            tracing::warn!(
                operation = "product_write_scope",
                "Product authenticated context could not be verified"
            );
            false
        }
    }
}

#[cfg(test)]
mod filterable_search_option_tests {
    use super::*;

    fn attribute(
        code: &str,
        scope: &str,
        is_filterable: bool,
        is_sortable: bool,
    ) -> crate::model::ProductAttributeSummary {
        crate::model::ProductAttributeSummary {
            id: uuid::Uuid::new_v4().to_string(),
            code: code.to_owned(),
            value_type: "select".to_owned(),
            scope: scope.to_owned(),
            is_localized: false,
            is_filterable,
            is_searchable: false,
            is_sortable,
            show_on_storefront: true,
            label: code.to_owned(),
        }
    }

    #[test]
    fn graphql_fallback_category_search_options_exclude_virtual_categories() {
        let category = |id: &str, kind: &str| crate::model::CatalogCategorySummary {
            id: id.to_owned(),
            code: id.to_owned(),
            slug: id.to_owned(),
            path: id.to_owned(),
            kind: kind.to_owned(),
            name: id.to_owned(),
            parent_id: None,
        };
        let options = structural_category_options([
            category("root", "structural"),
            category("smart", "virtual"),
        ]);
        let ids = options
            .into_iter()
            .map(|option| option.value)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["root".to_owned()]);
    }

    #[test]
    fn graphql_search_options_exclude_non_filterable_and_variant_only_attributes() {
        let options = filterable_attribute_options([
            attribute("color", "product", true, false),
            attribute("internal_rank", "product", false, true),
            attribute("variant_material", "variant", true, false),
            attribute("size", "both", true, true),
        ]);
        let codes = options
            .into_iter()
            .map(|option| option.value)
            .collect::<Vec<_>>();
        assert_eq!(codes, vec!["color", "size"]);
    }
}
