use crate::ports::taxonomy::{AsForumTaxonomyConnection, ForumTaxonomyPort, NoopForumTaxonomyPort};
use rustok_api::{PortActorKind, PortContext, StorageScope};
use rustok_core::{SecurityActorKind, SecurityContext};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};
use std::sync::Arc;
use uuid::Uuid;

use crate::audience::{
    ForumAudienceConstraints, ForumAudienceEvaluator, ForumAudienceFacts,
    ForumAudienceFactsResolver, SharedForumAudienceFactsPort,
};
use crate::error::{ForumError, ForumResult};

use super::category_audience::load_category_audience_policy_with_port;
use super::category_visibility::ForumCategoryVisibilityPolicyService;
use super::engagement_mode::ForumSettingsProviders;

/// Exact viewer identity used while composing inherited category audience layers.
#[derive(Clone, Debug)]
pub struct ForumCategoryAudienceViewer {
    security: SecurityContext,
    port_context: Option<PortContext>,
}

impl ForumCategoryAudienceViewer {
    pub fn public() -> Self {
        Self {
            security: SecurityContext::public_read(),
            port_context: None,
        }
    }

    pub fn authenticated(
        security: SecurityContext,
        port_context: PortContext,
    ) -> ForumResult<Self> {
        if security.is_public_read() {
            return Err(ForumError::Validation(
                "Forum category audience authenticated viewer cannot use public security"
                    .to_string(),
            ));
        }
        if security.actor_kind != SecurityActorKind::User {
            return Err(ForumError::Validation(
                "Forum category audience authenticated viewer requires a user security actor"
                    .to_string(),
            ));
        }
        let user_id = security.user_id.ok_or_else(|| {
            ForumError::Validation(
                "Forum category audience authenticated viewer requires a user identity".to_string(),
            )
        })?;
        if port_context.actor.kind != PortActorKind::User {
            return Err(ForumError::Validation(
                "Forum category audience facts context requires a user actor".to_string(),
            ));
        }
        let context_user_id = Uuid::parse_str(&port_context.actor.id).map_err(|_| {
            ForumError::Validation(
                "Forum category audience facts context actor is invalid".to_string(),
            )
        })?;
        if context_user_id != user_id {
            return Err(ForumError::Validation(
                "Forum category audience facts context actor does not match the viewer".to_string(),
            ));
        }
        Ok(Self {
            security,
            port_context: Some(port_context),
        })
    }

    /// Internal cursor projections carry no transport facts. Local selectors
    /// remain meaningful, but missing trust/membership facts never grant access.
    pub(super) fn for_contextless_read(security: SecurityContext) -> ForumResult<Self> {
        if security.is_public_read() {
            return Ok(Self::public());
        }
        if security.actor_kind == SecurityActorKind::User
            && security.user_id.is_none_or(|id| id.is_nil())
        {
            return Err(ForumError::forbidden(
                "Forum category read requires an authenticated user",
            ));
        }
        Ok(Self {
            security,
            port_context: None,
        })
    }

    pub fn is_authenticated(&self) -> bool {
        !self.security.is_public_read()
    }
}

/// Exact category visibility through the inherited public/authenticated floor and
/// every normalized richer category audience layer.
pub struct ForumCategoryAudienceVisibilityService {
    db: DatabaseConnection,
    facts_resolver: ForumAudienceFactsResolver,
    settings: ForumSettingsProviders,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
}

impl ForumCategoryAudienceVisibilityService {
    pub fn new(db: DatabaseConnection, facts_port: Option<SharedForumAudienceFactsPort>) -> Self {
        Self {
            db,
            facts_resolver: ForumAudienceFactsResolver::new(facts_port),
            settings: ForumSettingsProviders::default(),
            taxonomy_port: Arc::new(NoopForumTaxonomyPort),
        }
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub fn without_facts_provider(db: DatabaseConnection) -> Self {
        Self::new(db, None)
    }

    pub async fn anonymous_reading_allowed(&self, storage: StorageScope) -> ForumResult<bool> {
        self.settings
            .anonymous_reading_allowed(storage.for_adapter())
            .await
    }

    /// Missing, foreign, base-floor-denied and richer-audience-denied categories
    /// all resolve to `false` without exposing which policy rejected the target.
    pub async fn is_category_visible(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        viewer: &ForumCategoryAudienceViewer,
    ) -> ForumResult<bool> {
        self.validate_viewer_context(storage, viewer)?;
        if !viewer.is_authenticated()
            && !self
                .settings
                .anonymous_reading_allowed(storage.for_adapter())
                .await?
        {
            return Ok(false);
        }

        if !ForumCategoryVisibilityPolicyService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_category_visible_to_viewer(storage, category_id, viewer.is_authenticated())
            .await?
        {
            return Ok(false);
        }

        self.policy_allows(&self.db, storage, category_id, viewer)
            .await
    }

    /// Authenticated category subscription writes retain the policy and hierarchy
    /// reads in the caller's transaction, after its category-tree writer lock.
    /// Authenticated viewers satisfy the base visibility floor; the policy loader
    /// verifies category membership and every inherited richer audience layer.
    pub(crate) async fn is_authenticated_category_visible_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        category_id: Uuid,
        viewer: &ForumCategoryAudienceViewer,
    ) -> ForumResult<bool> {
        self.validate_viewer_context(storage, viewer)?;
        if !viewer.is_authenticated() {
            return Err(ForumError::Validation(
                "Forum category write visibility requires an authenticated viewer".to_string(),
            ));
        }
        self.policy_allows(txn, storage, category_id, viewer).await
    }

    async fn policy_allows<C: ConnectionTrait + AsForumTaxonomyConnection>(
        &self,
        connection: &C,
        storage: StorageScope,
        category_id: Uuid,
        viewer: &ForumCategoryAudienceViewer,
    ) -> ForumResult<bool> {
        let policy = match load_category_audience_policy_with_port(
            self.taxonomy_port.as_ref(),
            connection,
            connection.as_forum_taxonomy_connection(),
            storage,
            category_id,
        )
        .await
        {
            Ok(policy) => policy,
            Err(ForumError::CategoryNotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };

        for layer in &policy.effective_layers {
            if !self
                .constraints_allow(storage.for_adapter(), &layer.constraints, viewer)
                .await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn validate_viewer_context(
        &self,
        storage: StorageScope,
        viewer: &ForumCategoryAudienceViewer,
    ) -> ForumResult<()> {
        let Some(context) = viewer.port_context.as_ref() else {
            return Ok(());
        };
        let context_tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            ForumError::Validation(
                "Forum category audience facts context tenant is invalid".to_string(),
            )
        })?;
        if context_tenant_id != storage.for_adapter() {
            return Err(ForumError::Validation(
                "Forum category audience facts context tenant does not match the request"
                    .to_string(),
            ));
        }
        Ok(())
    }

    async fn constraints_allow(
        &self,
        tenant_id: Uuid,
        constraints: &ForumAudienceConstraints,
        viewer: &ForumCategoryAudienceViewer,
    ) -> ForumResult<bool> {
        if viewer.security.is_public_read() {
            return Ok(ForumAudienceEvaluator::decide(
                tenant_id,
                constraints,
                &viewer.security,
                &ForumAudienceFacts::default(),
            )?
            .allowed);
        }

        let Some(context) = viewer.port_context.as_ref() else {
            let facts = viewer
                .security
                .user_id
                .map(|user_id| ForumAudienceFacts {
                    tenant_id,
                    user_id,
                    ..ForumAudienceFacts::default()
                })
                .unwrap_or_default();
            return Ok(ForumAudienceEvaluator::decide(
                tenant_id,
                constraints,
                &viewer.security,
                &facts,
            )?
            .allowed);
        };
        let mut facts = self
            .facts_resolver
            .resolve_for_constraints(tenant_id, context.clone(), &viewer.security, constraints)
            .await?;

        // Local allow/deny/role decisions intentionally avoid owner-port calls.
        // Bind the empty result to the exact viewer before evaluator validation.
        if facts == ForumAudienceFacts::default() {
            facts.tenant_id = tenant_id;
            facts.user_id = viewer.security.user_id.ok_or_else(|| {
                ForumError::Validation(
                    "Forum category audience authenticated viewer is missing user_id".to_string(),
                )
            })?;
        }

        Ok(
            ForumAudienceEvaluator::decide(tenant_id, constraints, &viewer.security, &facts)?
                .allowed,
        )
    }
}
