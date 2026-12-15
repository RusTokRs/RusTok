use rustok_api::{
    HostRuntimeContext, PortError, RuntimeLocale, module_policy::ModuleEffectivePolicyView,
};
use rustok_newsletter_ports::{
    ContentFetchRequest, ContentSourceSlug, NewsletterContentItem, NewsletterStorefrontBase,
    embedded::NewsletterContentSources,
};
use uuid::Uuid;

const LIMIT_PER_SOURCE: usize = 10;

pub(crate) async fn fetch_for_sources(
    host: &HostRuntimeContext,
    policy: &ModuleEffectivePolicyView,
    tenant_id: Uuid,
    slugs: &[ContentSourceSlug],
    locale: &RuntimeLocale,
    storefront: Option<&NewsletterStorefrontBase>,
) -> Result<Vec<NewsletterContentItem>, PortError> {
    let sources = host
        .shared_get::<NewsletterContentSources>()
        .unwrap_or_default();
    // Admit every configured source under the same tenant policy before
    // invoking module code. A partial digest is not a success.
    let contributions = slugs
        .iter()
        .map(|slug| {
            let source = sources.get(slug).ok_or_else(|| {
                PortError::unavailable(
                    "newsletter.content_source_unavailable",
                    format!("Newsletter content source `{slug}` is not registered"),
                )
            })?;
            if !policy
                .decisions
                .iter()
                .any(|decision| decision.module_slug == source.owner() && decision.enabled)
            {
                return Err(PortError::forbidden(
                    "newsletter.content_source_disabled",
                    format!("Newsletter content source `{slug}` is not enabled for this tenant"),
                ));
            }
            Ok((slug, source))
        })
        .collect::<Result<Vec<_>, PortError>>()?;

    let mut items = Vec::new();
    for (slug, source) in contributions {
        let provider = source.build(host).ok_or_else(|| {
            PortError::unavailable(
                "newsletter.content_source_unavailable",
                format!("Newsletter content source `{slug}` could not be initialized"),
            )
        })?;
        if provider.source_slug() != *slug {
            return Err(content_contract_violation(slug));
        }
        let fetched = provider
            .fetch_content(ContentFetchRequest {
                tenant_id,
                source_slug: slug.clone(),
                locale: Some(locale.as_str().to_owned()),
                since: None,
                limit: LIMIT_PER_SOURCE,
            })
            .await
            .map_err(|_| {
                tracing::warn!(source = %slug, "Newsletter content provider failed");
                PortError::unavailable(
                    "newsletter.content_fetch_failed",
                    format!("Newsletter content source `{slug}` could not provide content"),
                )
            })?;
        if fetched.len() > LIMIT_PER_SOURCE || fetched.iter().any(|item| item.source_slug != *slug)
        {
            return Err(content_contract_violation(slug));
        }
        items.extend(fetched.into_iter().map(|mut item| {
            if let Some((route, base)) = item.storefront_route.as_ref().zip(storefront) {
                item.url = Some(route.resolve_on(base).into());
            }
            item
        }));
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.published_at));
    Ok(items)
}

fn content_contract_violation(slug: &ContentSourceSlug) -> PortError {
    PortError::invariant_violation(
        "newsletter.content_source_contract_violation",
        format!("Newsletter content source `{slug}` returned an invalid response"),
    )
}
