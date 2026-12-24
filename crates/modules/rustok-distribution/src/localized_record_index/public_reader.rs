use std::{collections::HashMap, sync::Arc, time::Duration};

use chrono::Utc;
use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind,
    SharedStaticModuleSettingsReader,
    localized_index::{
        LocalizedIndexKey, LocalizedIndexPublicPage, LocalizedIndexPublicReader,
        LocalizedIndexPublicRecord, LocalizedIndexPublicScope, LocalizedIndexReader,
        LocalizedIndexRow, LocalizedPublicSearch, LocalizedSearchTransport,
        MAX_LOCALIZED_INDEX_LOAD,
    },
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
};
use rustok_index::{
    IndexQueryExecutionError, IndexSourceContinuationScope, LocaleKey,
    PersistedSchemaReadinessFailure, SchemaRef, SharedIndexBrowseContinuationProvider,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry,
    infrastructure::postgres::{LocalizedBrowseCandidate, scan_localized_browse_candidates},
};
use rustok_search::{
    PgSearchEngine, SearchAudienceRegistry, SearchDictionaryService, SearchQuery,
    SearchRankingProfile, StorefrontSearchAudienceContext, StorefrontSearchTransport,
    execute_audience_eligible_search, resolve_trusted_storefront_channel,
};
use uuid::Uuid;

use super::cache::DetailCache;

const READ_TIMEOUT: Duration = Duration::from_secs(6);
const WINDOW: u16 = MAX_LOCALIZED_INDEX_LOAD as u16;

pub(super) struct PublicReader {
    pub reader: Arc<dyn LocalizedIndexReader>,
    pub schema: SchemaRef,
    pub module: &'static str,
    pub discovery_key: &'static str,
    pub public_cache: bool,
}

#[async_trait::async_trait]
impl LocalizedIndexPublicReader for PublicReader {
    async fn list(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        first: u32,
        after: Option<&str>,
    ) -> Result<LocalizedIndexPublicPage, PortError> {
        if !(1..=u32::from(WINDOW)).contains(&first) {
            return Err(PortError::validation(
                "localized_index.invalid_page",
                "Invalid page size",
            ));
        }
        let locale = locale(scope)?;
        tokio::time::timeout(READ_TIMEOUT, async {
            if !self.allowed(host, scope).await? {
                return Ok(LocalizedIndexPublicPage::default());
            }
            let page = self
                .browse(host, scope, locale, first as usize, after)
                .await?;
            if (!page.items.is_empty() || page.next_cursor.is_some())
                && !self.allowed(host, scope).await?
            {
                return Ok(LocalizedIndexPublicPage::default());
            }
            Ok(page)
        })
        .await
        .map_err(|_| timed_out())?
    }

    async fn get(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        id: Uuid,
    ) -> Result<Option<LocalizedIndexPublicRecord>, PortError> {
        let locale = locale(scope)?;
        tokio::time::timeout(READ_TIMEOUT, async {
            if id.is_nil() || !self.allowed(host, scope).await? {
                return Ok(None);
            }
            let record = self.read_detail(host, scope, &locale, id).await?;
            if record.is_some() && !self.allowed(host, scope).await? {
                return Ok(None);
            }
            Ok(record)
        })
        .await
        .map_err(|_| timed_out())?
    }

    async fn search(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        query: LocalizedPublicSearch<'_>,
    ) -> Result<(LocalizedIndexPublicPage, bool), PortError> {
        let locale = locale(scope)?.as_str().to_owned();
        let term = query.term.trim();
        let offset = query
            .page
            .unwrap_or(1)
            .checked_sub(1)
            .and_then(|page| page.checked_mul(query.first))
            .filter(|offset| *offset <= 10_000)
            .ok_or_else(invalid_search)? as usize;
        if !(1..=50).contains(&query.first)
            || term.is_empty()
            || term.chars().count() > 200
            || term.contains('\0')
        {
            return Err(invalid_search());
        }
        let limit = query.first as usize;
        let transport = match query.transport {
            LocalizedSearchTransport::Graphql => StorefrontSearchTransport::Graphql,
            LocalizedSearchTransport::NativeServer => StorefrontSearchTransport::NativeServer,
        };
        tokio::time::timeout(READ_TIMEOUT, async {
            if !self.allowed(host, scope).await? {
                return Ok((LocalizedIndexPublicPage::default(), false));
            }
            let registry = host
                .shared_get::<SearchAudienceRegistry>()
                .ok_or_else(unavailable)?;
            if !registry.is_gated(self.module) {
                return Err(unavailable());
            }
            let request = rustok_api::RequestContext {
                tenant_id: scope.tenant_id,
                user_id: None,
                channel_id: Some(scope.channel_id),
                channel_slug: scope.channel_slug.clone(),
                channel_resolution_source: None,
                locale,
                correlation_id: scope.correlation_id.clone(),
            };
            let channel = resolve_trusted_storefront_channel(&request, scope.tenant_id, None)
                .map_err(internal)?;
            let db = host.db();
            let transform = SearchDictionaryService::transform_query(db, scope.tenant_id, term)
                .await
                .map_err(internal)?;
            let result = execute_audience_eligible_search(
                db,
                &PgSearchEngine::new(host.db_clone()),
                SearchQuery {
                    tenant_id: Some(scope.tenant_id),
                    locale: Some(request.locale.clone()),
                    channel_id: None,
                    original_query: transform.original_query,
                    query: transform.effective_query,
                    ranking_profile: SearchRankingProfile::Balanced,
                    preset_key: None,
                    limit,
                    offset,
                    published_only: true,
                    entity_types: vec![self.schema.entity.as_str().into()],
                    source_modules: vec![self.module.into()],
                    statuses: vec!["published".into()],
                    category_ids: Vec::new(),
                    tag: None,
                    attribute_filters: Vec::new(),
                    sort_attribute_code: None,
                    sort_desc: false,
                },
                &channel,
                StorefrontSearchAudienceContext {
                    registry: &registry,
                    category_scope: None,
                    auth: None,
                    request_context: Some(request),
                    transport,
                },
            )
            .await
            .map_err(|error| match error {
                rustok_core::Error::Validation(message) => {
                    PortError::validation("localized_search.invalid_query", message)
                }
                other => internal(other),
            })?;
            if result.total > 0 && !self.allowed(host, scope).await? {
                return Ok((LocalizedIndexPublicPage::default(), false));
            }
            let has_more = ((offset + limit) as u64) < result.total && offset + limit <= 10_000;
            Ok((
                LocalizedIndexPublicPage {
                    items: result
                        .items
                        .into_iter()
                        .map(|item| LocalizedIndexPublicRecord {
                            id: item.id,
                            title: item.title,
                        })
                        .collect(),
                    next_cursor: None,
                },
                has_more,
            ))
        })
        .await
        .map_err(|_| timed_out())?
    }
}

fn invalid_search() -> PortError {
    PortError::validation("localized_search.invalid_page", "Invalid search or page")
}

impl PublicReader {
    async fn read_detail(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        locale: &LocaleKey,
        id: Uuid,
    ) -> Result<Option<LocalizedIndexPublicRecord>, PortError> {
        let fetch = || async {
            let mut rows = self.read_exact(scope, locale, vec![id]).await?;
            Ok::<_, PortError>(
                rows.remove(&id)
                    .and_then(|row| row.published_title.map(|title| (row.revision, title))),
            )
        };
        if self.public_cache
            && let Some(runtime) = host.shared_get::<rustok_cache::CacheRuntime>()
        {
            let revision = self
                .reader
                .published_revision(
                    scope.tenant_id,
                    LocalizedIndexKey {
                        id,
                        locale: locale.as_str().to_owned(),
                    },
                )
                .await
                .map_err(internal)?;
            let Some(revision) = revision else {
                return Ok(None);
            };
            let cache = DetailCache {
                module: self.module,
                scope,
                locale,
                id,
                revision,
            };
            return Ok(cache
                .load(&runtime, fetch)
                .await?
                .map(|title| LocalizedIndexPublicRecord { id, title }));
        }
        Ok(fetch()
            .await?
            .map(|(_, title)| LocalizedIndexPublicRecord { id, title }))
    }

    async fn browse(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        locale: LocaleKey,
        first: usize,
        after: Option<&str>,
    ) -> Result<LocalizedIndexPublicPage, PortError> {
        let provider = host
            .shared_get::<SharedIndexBrowseContinuationProvider>()
            .ok_or_else(unavailable)?;
        let sources = host
            .shared_get::<SharedIndexSourceRegistry>()
            .ok_or_else(unavailable)?;
        let cursor_scope = IndexSourceContinuationScope::for_locale(
            scope.tenant_id,
            self.schema.clone(),
            locale.clone(),
            &sources,
        )
        .map_err(internal)?;
        let continuation = provider.0.resolve().await.map_err(internal)?;
        let start = after
            .map(|token| {
                continuation
                    .open(&cursor_scope, scope.channel_id, token, Utc::now())
                    .map_err(|_| invalid_cursor())
            })
            .transpose()?;

        let schemas = host
            .shared_get::<SharedIndexSchemaRegistry>()
            .ok_or_else(unavailable)?;
        let mut candidates = match scan_localized_browse_candidates(
            host.db(),
            schemas.registry(),
            scope.tenant_id,
            &self.schema,
            &locale,
            start,
            WINDOW + 1,
        )
        .await
        {
            Ok(candidates) => candidates,
            Err(IndexQueryExecutionError::SchemaNotReady {
                reason: PersistedSchemaReadinessFailure::Missing,
                ..
            }) => return Ok(LocalizedIndexPublicPage::default()),
            Err(error) => return Err(internal(error)),
        };
        let more_candidates = candidates.len() > usize::from(WINDOW);
        candidates.truncate(usize::from(WINDOW));

        let owner_rows = self
            .read_exact(
                scope,
                &locale,
                candidates.iter().map(|row| row.id).collect(),
            )
            .await?;
        let (items, resume) = admitted_page(candidates, owner_rows, first, more_candidates);
        let next_cursor = resume
            .map(|after_candidate| {
                continuation
                    .seal(&cursor_scope, scope.channel_id, after_candidate, Utc::now())
                    .map(|token| token.into_string())
                    .map_err(internal)
            })
            .transpose()?;
        Ok(LocalizedIndexPublicPage { items, next_cursor })
    }

    async fn read_exact(
        &self,
        scope: &LocalizedIndexPublicScope,
        locale: &LocaleKey,
        ids: Vec<Uuid>,
    ) -> Result<HashMap<Uuid, LocalizedIndexRow>, PortError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        debug_assert!(ids.len() <= MAX_LOCALIZED_INDEX_LOAD);
        let keys = ids
            .iter()
            .map(|id| LocalizedIndexKey {
                id: *id,
                locale: locale.as_str().to_owned(),
            })
            .collect();
        let mut checked = HashMap::new();
        let owner_rows = self
            .reader
            .load(scope.tenant_id, keys)
            .await
            .map_err(internal)?;
        for row in owner_rows {
            if row.tenant_id != scope.tenant_id
                || row.key.locale != locale.as_str()
                || ids.binary_search(&row.key.id).is_err()
                || checked.insert(row.key.id, row).is_some()
            {
                return Err(PortError::invariant_violation(
                    "localized_index.invalid_owner_batch",
                    "Invalid owner publication data",
                ));
            }
        }
        Ok(checked)
    }

    async fn allowed(
        &self,
        host: &HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
    ) -> Result<bool, PortError> {
        let Some(slug) = scope.channel_slug.as_deref() else {
            return Ok(false);
        };
        let policy = host
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(unavailable)?;
        let view = tokio::time::timeout(Duration::from_secs(2), policy.0.resolve(scope.tenant_id))
            .await
            .map_err(|_| timed_out())?
            .map_err(internal)?;
        if !view
            .decisions
            .iter()
            .any(|decision| decision.module_slug == self.module && decision.enabled)
        {
            return Ok(false);
        }
        let settings = host
            .shared_get::<SharedStaticModuleSettingsReader>()
            .ok_or_else(unavailable)?;
        if !super::discovery_allowed(&settings, scope.tenant_id, self.module, self.discovery_key)
            .await?
        {
            return Ok(false);
        }
        let channel = host
            .shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
            .unwrap_or_else(|| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>())
            .ok_or_else(unavailable)?;
        let context = PortContext::new(
            scope.tenant_id.to_string(),
            PortActor::service(self.module),
            scope.locale.clone(),
            scope.correlation_id.clone(),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match tokio::time::timeout(
            Duration::from_secs(2),
            resolve_verified_active_selection(
                channel.as_ref(),
                context,
                scope.tenant_id,
                ChannelSelection::IdAndSlug {
                    id: scope.channel_id,
                    slug: slug.into(),
                },
            ),
        )
        .await
        .map_err(|_| timed_out())?
        {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind,
                    PortErrorKind::NotFound | PortErrorKind::Validation
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

fn admitted_page(
    candidates: Vec<LocalizedBrowseCandidate>,
    mut owner_rows: HashMap<Uuid, LocalizedIndexRow>,
    first: usize,
    more_candidates: bool,
) -> (Vec<LocalizedIndexPublicRecord>, Option<Uuid>) {
    let mut items = Vec::with_capacity(first);
    let mut last_checked = None;
    for candidate in candidates {
        let current_title = owner_rows
            .remove(&candidate.id)
            .filter(|row| row.revision == candidate.revision)
            .and_then(|row| row.published_title);
        if let Some(title) = current_title {
            if items.len() == first {
                // Resume before this admitted lookahead so it can appear on the next page.
                return (items, last_checked);
            }
            items.push(LocalizedIndexPublicRecord {
                id: candidate.id,
                title,
            });
        }
        last_checked = Some(candidate.id);
    }
    (items, last_checked.filter(|_| more_candidates))
}

fn locale(scope: &LocalizedIndexPublicScope) -> Result<LocaleKey, PortError> {
    if scope.tenant_id.is_nil() || scope.channel_id.is_nil() {
        return Err(PortError::forbidden(
            "localized_index.invalid_scope",
            "Invalid public request scope",
        ));
    }
    LocaleKey::new(&scope.locale)
        .map_err(|_| PortError::validation("localized_index.invalid_locale", "Invalid locale"))
}

fn invalid_cursor() -> PortError {
    PortError::validation(
        "localized_index.invalid_cursor",
        "Invalid continuation cursor",
    )
}

fn internal(error: impl std::fmt::Display) -> PortError {
    tracing::error!(%error, "Localized public Index read failed");
    unavailable()
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "localized_index.unavailable",
        "Public records are temporarily unavailable",
    )
}

fn timed_out() -> PortError {
    PortError::timeout(
        "localized_index.timeout",
        "Public records request timed out",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    fn candidate(id: u128) -> LocalizedBrowseCandidate {
        LocalizedBrowseCandidate {
            id: Uuid::from_u128(id),
            revision: NonZeroU64::new(1).unwrap(),
        }
    }

    fn row(id: u128, revision: u64, title: Option<&str>) -> (Uuid, LocalizedIndexRow) {
        let id = Uuid::from_u128(id);
        (
            id,
            LocalizedIndexRow {
                tenant_id: Uuid::from_u128(1000),
                key: LocalizedIndexKey {
                    id,
                    locale: "en".into(),
                },
                revision: NonZeroU64::new(revision).unwrap(),
                published_title: title.map(str::to_owned),
                publication_times: None,
            },
        )
    }

    #[test]
    fn lookahead_remains_available_after_stale_rows_are_skipped() {
        let (page, resume) = admitted_page(
            (1..=5).map(candidate).collect(),
            [
                row(1, 2, Some("Edited")),
                row(2, 1, Some("Current")),
                row(3, 1, None),
                row(4, 1, Some("Next")),
            ]
            .into(),
            1,
            false,
        );
        assert_eq!(
            page.iter().map(|row| row.id).collect::<Vec<_>>(),
            [Uuid::from_u128(2)]
        );
        assert_eq!(resume, Some(Uuid::from_u128(3)));
    }

    #[test]
    fn stale_only_page_can_advance_to_a_later_candidate_window() {
        for more_candidates in [true, false] {
            let (page, resume) = admitted_page(
                (1..=u128::from(WINDOW)).map(candidate).collect(),
                HashMap::new(),
                1,
                more_candidates,
            );
            assert!(page.is_empty());
            assert_eq!(
                resume,
                more_candidates.then_some(Uuid::from_u128(WINDOW.into()))
            );
        }
    }
}
