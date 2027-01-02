use async_trait::async_trait;
use rustok_api::{
    PortError, PortErrorKind, SharedStaticModuleSettingsReader, StorageScope,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_core::SecurityContext;
use rustok_forum::FORUM_MODULE_SLUG;
use rustok_forum::{
    ForumCategoryReadOperation, ForumCategoryReadTransport, ForumError, ForumSearchResultCandidate,
    ForumSearchResultCandidateKind, ForumSearchResultEligibilityService, ForumSettingsProviders,
    SharedForumAudienceFactsPort, category_read_audience_port_context,
};
use rustok_search::{SearchAudiencePolicyPort, SearchAudienceRequest, StorefrontSearchTransport};
use sea_orm::DatabaseConnection;

#[derive(Clone)]
pub(crate) struct ServerForumSearchResultEligibilityPort {
    db: DatabaseConnection,
    module_policy: SharedModuleEffectivePolicyReader,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    settings_reader: Option<SharedStaticModuleSettingsReader>,
    taxonomy_port: Option<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>,
}

impl ServerForumSearchResultEligibilityPort {
    pub(crate) fn new(
        db: DatabaseConnection,
        module_policy: SharedModuleEffectivePolicyReader,
        audience_facts: Option<SharedForumAudienceFactsPort>,
        settings_reader: Option<SharedStaticModuleSettingsReader>,
        taxonomy_port: Option<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>,
    ) -> Self {
        Self {
            db,
            module_policy,
            audience_facts,
            settings_reader,
            taxonomy_port,
        }
    }

    fn service(&self) -> ForumSearchResultEligibilityService {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                ForumSearchResultEligibilityService::with_audience_facts(self.db.clone(), facts)
            }
            None => ForumSearchResultEligibilityService::new(self.db.clone()),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        match self.settings_reader.clone() {
            Some(reader) => service.with_settings_providers(
                ForumSettingsProviders::default().with_static_reader(reader),
            ),
            None => service,
        }
    }

    pub(crate) async fn public_forum_discovery_allowed(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<bool, PortError> {
        let storage = StorageScope::try_from(tenant_id)?;
        ensure_forum_enabled(&self.module_policy, tenant_id).await?;
        self.service()
            .public_discovery_allowed(storage)
            .await
            .map_err(map_forum_error)
    }

    pub(crate) async fn filter_forum_result_candidates(
        &self,
        request: SearchAudienceRequest,
    ) -> Result<Vec<uuid::Uuid>, PortError> {
        let storage = StorageScope::try_from(request.tenant_id)?;
        if request.candidates.is_empty() {
            return Ok(Vec::new());
        }
        ensure_forum_enabled(&self.module_policy, request.tenant_id).await?;
        let locale = request.locale.trim();
        if locale.is_empty() {
            return Err(PortError::validation(
                "forum.search_result_eligibility.locale_required",
                "Forum Search result eligibility requires a locale",
            ));
        }
        if request
            .auth
            .as_ref()
            .is_some_and(|auth| auth.tenant_id != request.tenant_id)
        {
            return Err(PortError::validation(
                "forum.search_result_eligibility.auth_tenant_mismatch",
                "Forum Search result eligibility auth tenant does not match the request",
            ));
        }
        if let Some(context) = request.request_context.as_ref() {
            if context.tenant_id != request.tenant_id {
                return Err(PortError::validation(
                    "forum.search_result_eligibility.request_tenant_mismatch",
                    "Forum Search result eligibility request tenant does not match the request",
                ));
            }
            if let Some(auth) = request.auth.as_ref()
                && context.user_id != Some(auth.user_id)
            {
                return Err(PortError::validation(
                    "forum.search_result_eligibility.request_actor_mismatch",
                    "Forum Search result eligibility request actor does not match auth",
                ));
            }
        }
        let forum_candidates = request
            .candidates
            .iter()
            .filter_map(to_forum_candidate)
            .collect::<Vec<_>>();
        let service = self.service();
        // Do not downgrade an authenticated Search caller to the public audience
        // merely because its Forum permission snapshot is narrower.
        let allowed = if let Some(auth) = request.auth.as_ref() {
            let transport = match request.transport {
                StorefrontSearchTransport::Graphql => ForumCategoryReadTransport::Graphql,
                StorefrontSearchTransport::NativeServer => ForumCategoryReadTransport::NativeServer,
            };
            let context = category_read_audience_port_context(
                transport,
                ForumCategoryReadOperation::SearchResultEligibility,
                request.tenant_id,
                auth,
                request.request_context.as_ref(),
                locale,
            )
            .map_err(map_forum_error)?;
            let security =
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
            service
                .filter_authenticated_storefront_visible(
                    storage,
                    security,
                    context,
                    &forum_candidates,
                )
                .await
        } else {
            let channel_slug = request
                .request_context
                .as_ref()
                .and_then(|context| context.channel_slug.as_deref());
            service
                .filter_public_storefront_visible(storage, channel_slug, &forum_candidates)
                .await
        }
        .map_err(map_forum_error)?;

        Ok(allowed
            .into_iter()
            .map(|candidate| candidate.document_id)
            .collect())
    }
}

#[async_trait]
impl SearchAudiencePolicyPort for ServerForumSearchResultEligibilityPort {
    fn source_module(&self) -> &'static str {
        FORUM_MODULE_SLUG
    }

    async fn public_discovery_allowed(&self, tenant_id: uuid::Uuid) -> Result<bool, PortError> {
        self.public_forum_discovery_allowed(tenant_id).await
    }

    async fn filter_eligible_candidates(
        &self,
        request: SearchAudienceRequest,
    ) -> Result<Vec<uuid::Uuid>, PortError> {
        self.filter_forum_result_candidates(request).await
    }
}

async fn ensure_forum_enabled(
    module_policy: &SharedModuleEffectivePolicyReader,
    tenant_id: uuid::Uuid,
) -> Result<(), PortError> {
    let enabled = super::effective_module_policy::search_module_is_enabled(
        module_policy,
        tenant_id,
        FORUM_MODULE_SLUG,
    )
    .await
    .map_err(|error| {
        tracing::error!(
            tenant_id = %tenant_id,
            error = ?error,
            "Failed to resolve tenant Forum module state for Search result eligibility"
        );
        PortError::unavailable(
            "forum.search_result_eligibility.module_state_unavailable",
            "Forum Search result eligibility is temporarily unavailable",
        )
    })?;
    if enabled {
        Ok(())
    } else {
        Err(PortError::not_found(
            "forum.search_result_eligibility.unavailable",
            "Forum Search result eligibility is unavailable",
        ))
    }
}

fn to_forum_candidate(
    candidate: &rustok_search::SearchCandidateDescriptor,
) -> Option<ForumSearchResultCandidate> {
    if candidate.source_module != FORUM_MODULE_SLUG {
        return None;
    }
    let kind = match candidate.entity_type.as_str() {
        "forum_category" => ForumSearchResultCandidateKind::Category,
        "forum_topic" => ForumSearchResultCandidateKind::Topic,
        "forum_reply" => ForumSearchResultCandidateKind::Reply,
        // A document outside the Forum entity vocabulary is not this owner's to
        // authorize; the neutral executor only sends candidates of its own module.
        _ => return None,
    };
    Some(ForumSearchResultCandidate {
        document_id: candidate.document_id,
        kind,
    })
}

fn map_forum_error(error: ForumError) -> PortError {
    let stable_code = error.stable_code().to_ascii_lowercase();
    let retryable = error.is_retryable();

    match error {
        ForumError::Validation(message) => PortError::validation(stable_code, message),
        ForumError::CategoryNotFound(_)
        | ForumError::TopicNotFound(_)
        | ForumError::ReplyNotFound(_) => {
            PortError::not_found(stable_code, "Forum Search result is unavailable")
        }
        ForumError::Forbidden(_) => {
            PortError::forbidden(stable_code, "Forum Search result is unavailable")
        }
        ForumError::CapabilityUnavailable { .. }
        | ForumError::CapabilityFailure { .. }
        | ForumError::Database(_)
        | ForumError::Internal(_) => PortError::new(
            PortErrorKind::Unavailable,
            stable_code,
            "Forum Search result eligibility is temporarily unavailable",
            retryable,
        ),
        _ => PortError::invariant_violation(
            stable_code,
            "Forum Search result eligibility could not be resolved safely",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forum_search_storage_errors_are_redacted() {
        let error = map_forum_error(ForumError::Database(sea_orm::DbErr::Custom(
            "database password=fixture-secret".into(),
        )));
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert!(error.retryable);
        assert!(!error.message.contains("fixture-secret"));
    }
}
