//! Canonical Product admin transport facade.
//!
//! Every Product admin surface reads the owner through this module. Transport
//! selection is profile-driven: native server functions serve SSR/hydrate builds,
//! while GraphQL serves CSR builds. A failed operation is never retried through a
//! different transport. Selected-transport errors are normalized by the bounded
//! `graphql_error_safety::GraphqlReadContext` before reaching the UI.
//!
//! Writes keep their retry and idempotency identity in `transport` and are
//! re-exported here so the mounted surface has one import path.

pub(crate) use crate::transport::attribute_lifecycle::{
    read as read_attribute_lifecycle, update as update_attribute_definition,
};
pub(crate) use crate::transport::{
    category_image::request as request_category_image, category_image_native::AdminCategoryImage,
};
use crate::transport::graphql_error_safety;
pub(crate) use crate::transport::graphql_fallback_mutations::{
    bind_category_attribute, bind_schema_attribute, clear_detached_product_attribute_values,
    create_attribute_schema, create_catalog_category, create_category_attribute_group,
    create_product_attribute, create_product_attribute_option,
    create_product_attribute_schema_group, set_category_schema_mode,
};

use rustok_graphql::{GraphqlHttpError, GraphqlOperationError};

use crate::catalog_controls::ProductAdminListInput;
use crate::core::variant_mutation::{normalized_refusal, valid_revision};
use crate::core::write_journal::ProductWriteScope;
use crate::model::{
    CatalogCategoryList, ProductAdminBootstrap, ProductAttributeList, ProductAttributeSchemaList,
    ProductAttributeValueItem, ProductCatalogSearchOptions, ProductDetail, ProductDraft,
    ProductEffectiveForm, ProductList, ProductPricingDetail, ProductVariant, ShippingProfileList,
    VariantUpdateDraft,
};
use crate::transport as legacy;

use graphql_error_safety::{
    GraphqlMutationContext, GraphqlReadContext, SELECTED_PRODUCT_ADMIN_TRANSPORT,
};

pub(crate) type ApiError = GraphqlHttpError;

const PRODUCT_ADMIN_CATALOG_OPTIONS_OPERATION: &str = "fetch_catalog_search_options";
const PRODUCT_ADMIN_CATALOG_OPTIONS_PUBLIC_MESSAGE: &str =
    "Product catalog search options are temporarily unavailable";

/// Bounded private diagnostics for the public catalog search-options wrapper.
///
/// The selected transport returns an error as a `String`; that value is used
/// only to derive presence and character length. The captured text is not
/// logged and never becomes the public error.
struct CatalogSearchOptionsErrorContext {
    correlation_id: String,
    token_present: bool,
    tenant_slug_length: Option<usize>,
    locale_length: usize,
    selected_transport: &'static str,
}

impl CatalogSearchOptionsErrorContext {
    fn new(token: Option<&str>, tenant_slug: Option<&str>, locale: &str) -> Self {
        Self {
            correlation_id: format!(
                "product-admin-catalog-options:{PRODUCT_ADMIN_CATALOG_OPTIONS_OPERATION}:{}",
                uuid::Uuid::new_v4()
            ),
            token_present: token.is_some(),
            tenant_slug_length: tenant_slug.map(|value| value.chars().count()),
            locale_length: locale.chars().count(),
            selected_transport: SELECTED_PRODUCT_ADMIN_TRANSPORT,
        }
    }

    fn map_error(&self, raw_error: String) -> String {
        let raw_error_present = !raw_error.is_empty();
        let raw_error_length = raw_error.chars().count();

        tracing::error!(
            raw_error_present,
            raw_error_length,
            owner = "rustok_product.admin",
            owner_operation = PRODUCT_ADMIN_CATALOG_OPTIONS_OPERATION,
            correlation_id_present = !self.correlation_id.is_empty(),
            correlation_id_length = self.correlation_id.chars().count(),
            selected_transport = self.selected_transport,
            token_present = self.token_present,
            tenant_slug_length = ?self.tenant_slug_length,
            locale_length = self.locale_length,
            code = "product.admin_catalog_search_options_unavailable",
            "product admin catalog search options are unavailable"
        );

        PRODUCT_ADMIN_CATALOG_OPTIONS_PUBLIC_MESSAGE.to_string()
    }
}

pub(crate) async fn fetch_bootstrap(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ProductAdminBootstrap, ApiError> {
    let context = GraphqlReadContext::for_bootstrap(token.as_deref(), tenant_slug.as_deref());
    legacy::fetch_bootstrap(token, tenant_slug)
        .await
        .map_err(|error| context.map_error(error))
}

pub async fn fetch_catalog_search_options(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<ProductCatalogSearchOptions, String> {
    let context = CatalogSearchOptionsErrorContext::new(
        token.as_deref(),
        tenant_slug.as_deref(),
        locale.as_str(),
    );
    legacy::fetch_catalog_search_options(token, tenant_slug, locale)
        .await
        .map_err(|error| context.map_error(error))
}

pub(crate) async fn fetch_products(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: Option<String>,
    controls: ProductAdminListInput,
) -> Result<ProductList, ApiError> {
    let context = GraphqlReadContext::for_products(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        locale.as_deref(),
        controls.search.as_deref(),
        controls.status.as_deref(),
        controls.vendor.as_deref(),
        controls.category_id.as_deref(),
        controls.attribute_filters.len(),
    );

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        legacy::admin_catalog_native::fetch_products(tenant_id, locale, controls)
            .await
            .map_err(|error| context.map_error(GraphqlHttpError::Graphql(error.to_string())))
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        legacy::admin_catalog_graphql::fetch_products(
            token,
            tenant_slug,
            tenant_id,
            locale,
            controls,
        )
        .await
        .map_err(|error| context.map_error(error))
    }
}

/// Admin catalog facets use the transport selected for the current build profile.
///
/// Counting is optional and must never take the grid down: an owner without the admin facet
/// capability, or the selected transport rejecting the optional root, degrades to "no facets" so
/// the list itself keeps working. That is why this wrapper reports `Option` rather than an error.
pub(crate) async fn fetch_admin_catalog_facets(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: Option<String>,
    controls: ProductAdminListInput,
    facet_codes: Vec<String>,
) -> Option<Vec<crate::model::AdminCatalogFacet>> {
    let context = GraphqlReadContext::for_admin_catalog_facets(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        locale.as_deref(),
        controls.search.as_deref(),
        controls.status.as_deref(),
        controls.vendor.as_deref(),
        controls.category_id.as_deref(),
        controls.attribute_filters.len(),
    );

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        let _ = (token, tenant_slug);
        legacy::admin_catalog_native::fetch_admin_catalog_facets(
            tenant_id,
            locale,
            controls,
            facet_codes,
        )
        .await
        .map(Some)
        .unwrap_or_else(|error| {
            context.map_error(GraphqlHttpError::Graphql(error.to_string()));
            None
        })
    }

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        legacy::admin_catalog_graphql::fetch_facets(
            token,
            tenant_slug,
            tenant_id,
            locale,
            controls,
            facet_codes,
        )
        .await
        .map(Some)
        .unwrap_or_else(|error| {
            context.map_error(error);
            None
        })
    }
}

pub(crate) async fn fetch_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    locale: Option<String>,
) -> Result<Option<ProductDetail>, ApiError> {
    let context = GraphqlReadContext::for_product(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        id.as_str(),
        locale.as_deref(),
    );
    legacy::fetch_product(token, tenant_slug, tenant_id, id, locale)
        .await
        .map_err(|error| context.map_error(error))
}

#[expect(dead_code, reason = "reserved for future admin product pricing views")]
pub(crate) async fn fetch_product_pricing(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    locale: Option<String>,
    currency_code: Option<String>,
) -> Result<Option<ProductPricingDetail>, ApiError> {
    let context = GraphqlReadContext::for_product_pricing(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        id.as_str(),
        locale.as_deref(),
        currency_code.as_deref(),
    );
    legacy::fetch_product_pricing(token, tenant_slug, tenant_id, id, locale, currency_code)
        .await
        .map_err(|error| context.map_error(error))
}

pub(crate) async fn fetch_shipping_profiles(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
) -> Result<ShippingProfileList, ApiError> {
    let context = GraphqlReadContext::for_shipping_profiles(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
    );
    legacy::fetch_shipping_profiles(token, tenant_slug, tenant_id)
        .await
        .map_err(|error| context.map_error(error))
}

pub(crate) async fn fetch_product_attributes(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<ProductAttributeList, ApiError> {
    let context = GraphqlReadContext::for_product_attributes(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        locale.as_str(),
    );
    legacy::fetch_product_attributes(token, tenant_slug, tenant_id, locale)
        .await
        .map_err(|failure| context.map_error(failure))
}

pub(crate) async fn fetch_catalog_categories(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<CatalogCategoryList, ApiError> {
    let context = GraphqlReadContext::for_catalog_categories(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        locale.as_str(),
    );
    legacy::fetch_catalog_categories(token, tenant_slug, tenant_id, locale)
        .await
        .map_err(|failure| context.map_error(failure))
}

pub(crate) async fn fetch_attribute_schemas(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    locale: String,
) -> Result<ProductAttributeSchemaList, ApiError> {
    let context = GraphqlReadContext::for_attribute_schemas(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        locale.as_str(),
    );
    legacy::fetch_attribute_schemas(token, tenant_slug, tenant_id, locale)
        .await
        .map_err(|failure| context.map_error(failure))
}

pub(crate) async fn fetch_effective_product_form(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    product_id: Option<String>,
    category_id: Option<String>,
    locale: String,
) -> Result<Option<ProductEffectiveForm>, ApiError> {
    let context = GraphqlReadContext::for_effective_product_form(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        product_id.as_deref(),
        category_id.as_deref(),
        locale.as_str(),
    );
    legacy::fetch_effective_product_form(
        token,
        tenant_slug,
        tenant_id,
        product_id,
        category_id,
        locale,
    )
    .await
    .map_err(|failure| context.map_error(failure))
}

pub(crate) async fn fetch_product_attribute_values(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    product_id: String,
    locale: String,
) -> Result<Vec<ProductAttributeValueItem>, ApiError> {
    let context = GraphqlReadContext::for_product_attribute_values(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        product_id.as_str(),
        locale.as_str(),
    );
    legacy::fetch_product_attribute_values(token, tenant_slug, tenant_id, product_id, locale)
        .await
        .map_err(|failure| context.map_error(failure))
}

pub(crate) async fn create_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    draft: ProductDraft,
) -> Result<ProductDetail, ApiError> {
    let context = GraphqlMutationContext::for_create_product(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        user_id.as_str(),
        true,
    );
    legacy::create_product(token, tenant_slug, tenant_id, user_id, draft)
        .await
        .map_err(|mutation_error| context.map_error(mutation_error))
}

pub(crate) async fn update_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
    draft: ProductDraft,
) -> Result<ProductDetail, ApiError> {
    let context = GraphqlMutationContext::for_update_product(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        user_id.as_str(),
        id.as_str(),
        true,
    );
    legacy::update_product(token, tenant_slug, tenant_id, user_id, id, draft)
        .await
        .map_err(|mutation_error| context.map_error(mutation_error))
}

pub(crate) async fn change_product_status(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
    status: &str,
) -> Result<ProductDetail, ApiError> {
    let context = GraphqlMutationContext::for_change_product_status(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        user_id.as_str(),
        id.as_str(),
        Some(status),
    );
    legacy::change_product_status(token, tenant_slug, tenant_id, user_id, id, status)
        .await
        .map_err(|mutation_error| context.map_error(mutation_error))
}

pub(crate) async fn delete_product(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    user_id: String,
    id: String,
) -> Result<bool, ApiError> {
    let context = GraphqlMutationContext::for_delete_product(
        token.as_deref(),
        tenant_slug.as_deref(),
        tenant_id.as_str(),
        user_id.as_str(),
        id.as_str(),
    );
    legacy::delete_product(token, tenant_slug, tenant_id, user_id, id)
        .await
        .map_err(|mutation_error| context.map_error(mutation_error))
}

/// Image writes retain their lifecycle retry identity. Existing Variant mutations use the
/// immutable per-Product session journal below, not the process-local retry registry.
pub(crate) use legacy::{add_product_image, delete_product_image};

#[derive(Debug)]
pub(crate) enum VariantMutationOutcome {
    Updated(ProductVariant),
    Deleted,
    Rejected { code: String },
    Unknown,
}

fn definitive_variant_refusal(error: &GraphqlOperationError) -> Option<&'static str> {
    if !matches!(&error.error, GraphqlHttpError::Graphql(_)) {
        return None;
    }
    let metadata = error.extensions.as_ref()?;
    if metadata.retryable != Some(false) || metadata.outcome.as_deref() != Some("rejected") {
        return None;
    }
    normalized_refusal(metadata.code.as_deref()?)
}

pub(crate) async fn update_product_variant_with_key(
    token: Option<String>,
    tenant_slug: Option<String>,
    scope: ProductWriteScope,
    variant_id: String,
    idempotency_key: String,
    draft: VariantUpdateDraft,
) -> VariantMutationOutcome {
    let expected_variant_id = variant_id.clone();
    match legacy::product_lifecycle_graphql::update_product_variant(
        token,
        tenant_slug,
        scope.tenant_id,
        scope.actor_id,
        variant_id,
        idempotency_key,
        draft,
    )
    .await
    {
        Ok(saved) if saved.id == expected_variant_id && valid_revision(&saved.revision) => {
            VariantMutationOutcome::Updated(saved)
        }
        Ok(_) => VariantMutationOutcome::Unknown,
        Err(error) => definitive_variant_refusal(&error)
            .map(|code| VariantMutationOutcome::Rejected {
                code: code.to_owned(),
            })
            .unwrap_or(VariantMutationOutcome::Unknown),
    }
}

pub(crate) async fn delete_product_variant_with_key(
    token: Option<String>,
    tenant_slug: Option<String>,
    scope: ProductWriteScope,
    variant_id: String,
    expected_revision: String,
    idempotency_key: String,
) -> VariantMutationOutcome {
    match legacy::product_lifecycle_graphql::delete_product_variant(
        token,
        tenant_slug,
        scope.tenant_id,
        scope.actor_id,
        variant_id,
        expected_revision,
        idempotency_key,
    )
    .await
    {
        Ok(true) => VariantMutationOutcome::Deleted,
        // A false acknowledgement is not proof that the owner finalized a no-effect receipt.
        Ok(false) => VariantMutationOutcome::Unknown,
        Err(error) => definitive_variant_refusal(&error)
            .map(|code| VariantMutationOutcome::Rejected {
                code: code.to_owned(),
            })
            .unwrap_or(VariantMutationOutcome::Unknown),
    }
}

pub(crate) use crate::transport::variant_axes::{preview_variant_axes, set_variant_axes};

pub(crate) use crate::transport::variant_create::create_product_variant;
