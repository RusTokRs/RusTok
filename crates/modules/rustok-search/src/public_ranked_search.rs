use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortError, TenantLocale, is_valid_module_slug};
use rustok_search_ports::public_query::{
    PublicRankedHit, PublicRankedPage, PublicRankedSearchPort, PublicRankedSearchRequest,
    SharedPublicRankedSearchPort,
};
use sea_orm::{DatabaseConnection, DbBackend};

use crate::{
    PgSearchEngine, SearchAudienceRegistry, SearchDictionaryService, SearchQuery,
    SearchRankingProfile, StorefrontSearchAudienceContext, execute_audience_eligible_search,
    resolve_trusted_storefront_channel,
};

const MAX_OFFSET: usize = 10_000;

/// Compose once after the host has registered all selected publication sources.
pub fn in_process_public_ranked_search(
    db: DatabaseConnection,
    audience: SearchAudienceRegistry,
) -> SharedPublicRankedSearchPort {
    Arc::new(PublicRankedSearch { db, audience })
}

struct PublicRankedSearch {
    db: DatabaseConnection,
    audience: SearchAudienceRegistry,
}

#[async_trait]
impl PublicRankedSearchPort for PublicRankedSearch {
    async fn search(
        &self,
        request: PublicRankedSearchRequest<'_>,
    ) -> Result<PublicRankedPage, PortError> {
        let term = validate(&request)?;
        let channel = resolve_trusted_storefront_channel(request.scope, request.tenant_id, None)
            .map_err(|_| invalid_scope())?;
        if channel.channel_id.is_none() {
            return Err(invalid_scope());
        }
        if self.db.get_database_backend() != DbBackend::Postgres
            || !self.audience.is_gated(request.module)
        {
            return Err(unavailable());
        }

        let transform = SearchDictionaryService::transform_query(&self.db, request.tenant_id, term)
            .await
            .map_err(operation_error)?;
        let result = execute_audience_eligible_search(
            &self.db,
            &PgSearchEngine::new(self.db.clone()),
            SearchQuery {
                tenant_id: Some(request.tenant_id),
                locale: Some(request.scope.locale.clone()),
                channel_id: None,
                original_query: transform.original_query,
                query: transform.effective_query,
                ranking_profile: SearchRankingProfile::Balanced,
                preset_key: None,
                limit: request.limit,
                offset: request.offset,
                published_only: true,
                entity_types: vec![request.entity.into()],
                source_modules: vec![request.module.into()],
                statuses: vec!["published".into()],
                category_ids: Vec::new(),
                tag: None,
                attribute_filters: Vec::new(),
                sort_attribute_code: None,
                sort_desc: false,
            },
            &channel,
            StorefrontSearchAudienceContext {
                registry: &self.audience,
                category_scope: None,
                auth: None,
                request_context: Some(request.scope.clone()),
                transport: request.transport,
            },
        )
        .await
        .map_err(operation_error)?;

        let end = request.offset + request.limit;
        Ok(PublicRankedPage {
            items: result
                .items
                .into_iter()
                .map(|hit| PublicRankedHit {
                    id: hit.id,
                    title: hit.title,
                })
                .collect(),
            has_more: (end as u64) < result.total && end <= MAX_OFFSET,
        })
    }
}

fn validate<'a>(request: &PublicRankedSearchRequest<'a>) -> Result<&'a str, PortError> {
    let term = request.term.trim();
    if !is_valid_module_slug(request.module)
        || !is_valid_module_slug(request.entity)
        || TenantLocale::new(&request.scope.locale).is_err()
        || term.is_empty()
        || term.chars().count() > 200
        || term.contains('\0')
        || !(1..=50).contains(&request.limit)
        || request.offset > MAX_OFFSET
    {
        return Err(PortError::validation(
            "search.public_ranked.invalid",
            "Invalid public search scope or page",
        ));
    }
    Ok(term)
}

fn invalid_scope() -> PortError {
    PortError::forbidden(
        "search.public_ranked.scope",
        "Trusted tenant and Channel are required",
    )
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "search.public_ranked.unavailable",
        "Public ranked Search unavailable",
    )
}

fn operation_error(error: impl std::fmt::Display) -> PortError {
    tracing::error!(%error, "Public ranked Search failed");
    unavailable()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::RequestContext;
    use rustok_search_ports::public_query::StorefrontSearchTransport;
    use sea_orm::Database;
    use uuid::Uuid;

    fn scope() -> RequestContext {
        RequestContext {
            tenant_id: Uuid::new_v4(),
            user_id: None,
            channel_id: Some(Uuid::new_v4()),
            channel_slug: Some("main".into()),
            channel_resolution_source: None,
            locale: "fr".into(),
            correlation_id: "ranked-test".into(),
        }
    }

    fn request(scope: &RequestContext) -> PublicRankedSearchRequest<'_> {
        PublicRankedSearchRequest {
            tenant_id: scope.tenant_id,
            scope,
            module: "generated_notes",
            entity: "note",
            term: "  Magnolia  ",
            limit: 50,
            offset: MAX_OFFSET,
            transport: StorefrontSearchTransport::Graphql,
        }
    }

    #[test]
    fn public_ranked_window_validates_scope_and_bounds() {
        let scope = scope();
        assert_eq!(validate(&request(&scope)).unwrap(), "Magnolia");
        for invalid in [
            PublicRankedSearchRequest {
                limit: 0,
                ..request(&scope)
            },
            PublicRankedSearchRequest {
                limit: 51,
                ..request(&scope)
            },
            PublicRankedSearchRequest {
                offset: MAX_OFFSET + 1,
                ..request(&scope)
            },
            PublicRankedSearchRequest {
                term: " ",
                ..request(&scope)
            },
            PublicRankedSearchRequest {
                entity: "a b",
                ..request(&scope)
            },
        ] {
            assert_eq!(
                validate(&invalid).unwrap_err().code,
                "search.public_ranked.invalid"
            );
        }
    }

    #[tokio::test]
    async fn public_ranked_port_does_not_read_without_matching_channel_or_selected_backend() {
        let mut scope = scope();
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let port = in_process_public_ranked_search(db, Default::default());
        let error = |result: Result<PublicRankedPage, PortError>| match result {
            Err(error) => error.code,
            Ok(_) => panic!("must not return a page"),
        };
        assert_eq!(
            error(
                port.search(PublicRankedSearchRequest {
                    tenant_id: Uuid::new_v4(),
                    ..request(&scope)
                })
                .await
            ),
            "search.public_ranked.scope",
        );
        assert_eq!(
            error(port.search(request(&scope)).await),
            "search.public_ranked.unavailable"
        );
        scope.channel_slug = None;
        assert_eq!(
            error(port.search(request(&scope)).await),
            "search.public_ranked.scope"
        );
    }
}
