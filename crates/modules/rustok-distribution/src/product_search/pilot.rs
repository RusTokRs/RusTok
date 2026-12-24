//! Internal rehearsal entry for one deployment-selected scope. Not a public
//! transport and not a substitute for Search's storefront audience policy.

use rustok_api::RequestContext;
use rustok_search::{
    SearchQuery, SearchRankingProfile, SearchResult, resolve_trusted_storefront_channel,
};

use super::{
    CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelPort, Duration, Error, NamedProductCommerceFilter,
    NamedProductPriceBounds, NamedProductPriceFilter, NamedProductSearchBinding,
    NamedProductSearchError, NamedProductSearchInput, NativeProductNamedSearchReadPort,
    PgSearchEngine, PortActor, PortContext, ProductChannelProjectionScope, Uuid,
    search_named_product_catalog,
};
use rustok_search::pg_engine::NamedProductSearchCandidates;
use std::sync::Arc;

/// Operation input only: no scope, cohort, rank mode, deadline, or selected
/// price-list ID can arrive from this input. Only channel base price is exposed.
pub struct ProductSearchPilotQuery {
    pub text: String,
    pub offset: usize,
    pub limit: usize,
    pub axis_pairs: Vec<(Uuid, Uuid)>,
    pub facet_axes: Vec<Uuid>,
    pub in_stock_only: bool,
    pub base_price: Option<NamedProductPriceBounds>,
}

/// Run a catalog-only rehearsal using the host's existing trusted request
/// context. The scope is an explicit composition setting; absence means off.
/// The caller must authorize access to this internal operation. Do not use its
/// raw SearchResult as a public payload or skip the storefront audience check.
pub async fn search_pilot_product_catalog(
    engine: &PgSearchEngine,
    catalog: Arc<NativeProductNamedSearchReadPort>,
    channel: ChannelPort,
    enabled_scope: Option<&ProductChannelProjectionScope>,
    request: &RequestContext,
    input: ProductSearchPilotQuery,
) -> Result<SearchResult, NamedProductSearchError> {
    let denied = || Error::Forbidden("Product Search pilot scope is not admitted".into());
    let scope = enabled_scope.ok_or_else(denied)?;
    let trusted =
        resolve_trusted_storefront_channel(request, scope.tenant_id, Some(scope.channel_id))
            .map_err(|_| denied())?;
    if trusted.channel_slug.as_deref() != Some(scope.channel_slug.as_str())
        || request.locale != scope.locale
    {
        return Err(denied().into());
    }

    let text = input.text.trim();
    if text.is_empty()
        || text.len() > 256
        || input.limit == 0
        || input.limit > 50
        || input.offset > 10_000
    {
        return Err(Error::Validation("Invalid Product Search pilot input".into()).into());
    }

    let context = PortContext::new(
        scope.tenant_id.to_string(),
        PortActor::service("product-search-pilot"),
        scope.locale.clone(),
        request.correlation_id.clone(),
    )
    .with_channel(scope.channel_slug.clone())
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
    .with_deadline(Duration::from_secs(5));

    let query = SearchQuery {
        tenant_id: Some(scope.tenant_id),
        locale: Some(scope.locale.clone()),
        channel_id: Some(scope.channel_id),
        original_query: text.to_owned(),
        query: text.to_owned(),
        ranking_profile: SearchRankingProfile::Catalog,
        preset_key: None,
        limit: input.limit,
        offset: input.offset,
        published_only: true,
        entity_types: vec!["product".into()],
        source_modules: vec!["commerce".into()],
        statuses: vec![],
        category_ids: vec![],
        tag: None,
        attribute_filters: vec![],
        sort_attribute_code: None,
        sort_desc: false,
    };
    search_named_product_catalog(
        engine,
        NamedProductSearchBinding::new(catalog, None),
        channel,
        context,
        scope.channel_id,
        NamedProductSearchInput {
            query,
            candidates: NamedProductSearchCandidates::CompleteScope,
            axis_pairs: input.axis_pairs,
            facet_axes: input.facet_axes,
        },
        NamedProductCommerceFilter {
            price: input.base_price.map(NamedProductPriceFilter::Base),
            in_stock_only: input.in_stock_only,
        },
    )
    .await
}
