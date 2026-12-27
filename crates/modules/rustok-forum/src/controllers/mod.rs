use axum::routing::get;
use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rustok_api::{
    HostRuntimeContext, SharedStaticModuleSettingsReader,
    SharedStaticModuleSettingsTransactionReader, TenantContext,
};
use rustok_core::events::TransactionalEventBus;
use rustok_web::{HttpError, HttpResult};
use sea_orm::DatabaseConnection;

use crate::{
    ForumSettingsProviders, SharedForumAudienceFactsPort, SharedForumPostingPolicyFactsComposer,
};

pub mod categories;
pub mod category_commands;
pub mod category_lifecycle;
pub mod category_policy;
pub mod category_tree;
pub mod content_commands;
pub mod moderation;
pub mod quote_commands;
pub mod quote_content;
pub mod read_state;
pub mod replies;
pub mod subscriptions;
pub(crate) mod topic_redirect;
pub mod topics;
pub mod users;
pub mod widgets;

use std::sync::Arc;

use crate::ports::taxonomy::{ForumTaxonomyPort, NoopForumTaxonomyPort};

#[derive(Clone)]
pub struct ForumHttpRuntime {
    flex_runtime: Option<crate::ForumTopicFlexRuntime>,
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    posting_policy_facts: Option<SharedForumPostingPolicyFactsComposer>,
    settings_providers: ForumSettingsProviders,
    mention_reader: Option<crate::SharedForumMentionReader>,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
    channel_availability: crate::ForumChannelAvailability,
}

impl ForumHttpRuntime {
    fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }

    fn event_bus(&self) -> TransactionalEventBus {
        self.event_bus.clone()
    }

    pub(crate) fn category_service(&self) -> crate::CategoryService {
        crate::CategoryService::new(self.db_clone())
            .with_event_bus(self.event_bus())
            .with_taxonomy_port(self.taxonomy_port.clone())
    }

    fn quote_content_read_service(&self) -> crate::ForumQuoteContentReadService {
        crate::ForumQuoteContentReadService::new(self.db_clone(), self.audience_facts.clone())
            .with_settings_providers(self.settings_providers.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
    }

    fn quote_command_service(&self) -> crate::ForumQuoteCommandService {
        crate::ForumQuoteCommandService::new(self.db_clone())
            .with_event_bus(self.event_bus())
            .with_settings_providers(self.settings_providers.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .with_quote_audience_facts(self.audience_facts.clone())
            .with_mention_reader(self.mention_reader.clone())
    }

    fn topic_service(&self) -> crate::TopicService {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                crate::TopicService::with_audience_facts(self.db_clone(), self.event_bus(), facts)
            }
            None => crate::TopicService::new(self.db_clone(), self.event_bus()),
        };
        let service = service
            .with_flex_runtime(self.flex_runtime.clone())
            .with_settings_providers(self.settings_providers.clone())
            .with_taxonomy_port(self.taxonomy_port.clone());
        let service = service.with_mention_reader(self.mention_reader.clone());
        match self.posting_policy_facts.clone() {
            Some(composer) => service.with_posting_policy_facts(composer),
            None => service,
        }
    }

    fn reply_service(&self) -> crate::ReplyService {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                crate::ReplyService::with_audience_facts(self.db_clone(), self.event_bus(), facts)
            }
            None => crate::ReplyService::new(self.db_clone(), self.event_bus()),
        };
        let service = service
            .with_taxonomy_port(self.taxonomy_port.clone())
            .with_settings_providers(self.settings_providers.clone());
        let service = service.with_mention_reader(self.mention_reader.clone());
        match self.posting_policy_facts.clone() {
            Some(composer) => service.with_posting_policy_facts(composer),
            None => service,
        }
    }

    fn vote_service(&self) -> crate::VoteService {
        let service = crate::VoteService::new(self.db_clone())
            .with_event_bus(self.event_bus())
            .with_settings_providers(self.settings_providers.clone());
        let service = service.with_taxonomy_port(self.taxonomy_port.clone());
        match self.audience_facts.clone() {
            Some(facts) => service.with_audience_facts(facts),
            None => service,
        }
    }

    fn subscription_service(&self) -> crate::SubscriptionService {
        let service = crate::SubscriptionService::new(self.db_clone());
        let service = service.with_taxonomy_port(self.taxonomy_port.clone());
        match self.audience_facts.clone() {
            Some(facts) => service.with_audience_facts(facts),
            None => service,
        }
    }

    fn widget_preview_service(&self) -> crate::ForumWidgetPreviewService {
        crate::ForumWidgetPreviewService::new(
            self.db_clone(),
            self.event_bus(),
            self.audience_facts.clone(),
        )
        .with_flex_runtime(self.flex_runtime.clone())
        .with_taxonomy_port(self.taxonomy_port.clone())
        .with_settings_providers(self.settings_providers.clone())
    }

    fn moderation_service(&self) -> crate::ModerationService {
        let service = match self.audience_facts.clone() {
            Some(facts) => crate::ModerationService::with_audience_facts(
                self.db_clone(),
                self.event_bus(),
                facts,
            ),
            None => crate::ModerationService::new(self.db_clone(), self.event_bus()),
        };
        service.with_taxonomy_port(self.taxonomy_port.clone())
    }
}

impl ForumHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, crate::error::ForumError> {
        let event_bus = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                crate::error::ForumError::Validation(
                    "forum HTTP routes require TransactionalEventBus in HostRuntimeContext"
                        .to_string(),
                )
            })?;
        let settings_providers = ForumSettingsProviders::from_optional_readers(
            runtime.shared_get::<SharedStaticModuleSettingsReader>(),
            runtime.shared_get::<SharedStaticModuleSettingsTransactionReader>(),
        );

        let taxonomy_port = runtime
            .shared_get::<Arc<dyn ForumTaxonomyPort>>()
            .unwrap_or_else(|| Arc::new(NoopForumTaxonomyPort));

        Ok(Self {
            flex_runtime: runtime.shared_get(),
            db: runtime.db_clone(),
            event_bus,
            audience_facts: runtime.shared_get::<SharedForumAudienceFactsPort>(),
            posting_policy_facts: runtime.shared_get::<SharedForumPostingPolicyFactsComposer>(),
            mention_reader: runtime.shared_get::<crate::SharedForumMentionReader>(),
            settings_providers,
            taxonomy_port,
            channel_availability: crate::ForumChannelAvailability::from_host(runtime),
        })
    }
}

async fn ensure_forum_module_enabled(
    runtime: &ForumHttpRuntime,
    tenant_id: uuid::Uuid,
) -> HttpResult<()> {
    match rustok_api::is_tenant_module_enabled(&runtime.db_clone(), tenant_id, "forum").await {
        Ok(true) => Ok(()),
        Ok(false) => Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "MODULE_NOT_ENABLED",
            "Module 'forum' is not enabled for this tenant",
        )),
        Err(error) => {
            tracing::error!(
                tenant_id = %tenant_id,
                error = %error,
                "failed to verify Forum tenant-module lifecycle state"
            );
            Err(HttpError::internal(
                "The Forum operation could not be completed",
            ))
        }
    }
}

/// Enforces tenant-module lifecycle admission once at the owner HTTP entrypoint,
/// before any Forum handler performs authorization or domain work.
async fn enforce_forum_module_enabled(
    State(runtime): State<ForumHttpRuntime>,
    tenant: TenantContext,
    request: Request,
    next: Next,
) -> Response {
    if tenant.id.is_nil() {
        return HttpError::bad_request("invalid_tenant_id", "Tenant ID must not be nil")
            .into_response();
    }
    match ensure_forum_module_enabled(&runtime, tenant.id).await {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    }
}

fn engagement_storage(
    active: &TenantContext,
    actor: &rustok_api::AuthContext,
) -> HttpResult<rustok_api::StorageScope> {
    rustok_api::StorageScope::admitted(active, Some(actor), None).map_err(|_| {
        HttpError::forbidden("forum_storage_denied", "Forum storage admission refused")
    })
}

/// Map forum domain failures to stable HTTP semantics without exposing storage,
/// connector or internal implementation details.
pub(crate) fn map_forum_error(error: crate::ForumError) -> HttpError {
    use crate::ForumError;

    let code = error.stable_code();
    match error {
        ForumError::CategoryNotFound(_)
        | ForumError::TopicNotFound(_)
        | ForumError::ReplyNotFound(_)
        | ForumError::SolutionNotFound(_)
        | ForumError::TopicRouteNotFound
        | ForumError::CategoryRouteNotFound => {
            HttpError::not_found(code, "The requested forum resource was not found")
        }
        ForumError::Forbidden(_) => HttpError::forbidden(code, "Permission denied"),
        ForumError::RateLimited {
            retry_after_seconds,
        } => HttpError::new(
            StatusCode::TOO_MANY_REQUESTS,
            code,
            "Forum posting rate limit reached; retry later",
        )
        .with_retry_after(retry_after_seconds)
        .with_retryable(false),
        ForumError::RelationRevisionConflict
        | ForumError::SubscriptionRevisionConflict
        | ForumError::RelationRevisionUnavailable
        | ForumError::AttachmentSourceRevisionConflict { .. }
        | ForumError::TopicUpdateConflict(_)
        | ForumError::TopicMoveOperationConflict(_)
        | ForumError::TopicMergeOperationConflict(_)
        | ForumError::TopicForkOperationConflict(_)
        | ForumError::TopicReplyRangeMoveOperationConflict(_)
        | ForumError::TopicReplyRangeMoveSolutionConflict(_)
        | ForumError::TopicMergeSolutionConflict(_)
        | ForumError::TopicMergeAudienceReconciliationConflict(_)
        | ForumError::TopicMergeAudiencePolicyConflict(_)
        | ForumError::TopicMergeReadStateReconciliationConflict(_)
        | ForumError::TopicMergeSubscriptionReconciliationConflict(_)
        | ForumError::TopicMergeTagReconciliationConflict(_)
        | ForumError::TopicMergeVoteReconciliationConflict(_) => HttpError::new(
            StatusCode::CONFLICT,
            code,
            "The forum resource changed concurrently or requires explicit resolution",
        ),
        ForumError::TopicClosed
        | ForumError::TopicArchived
        | ForumError::TopicAwaitingModeration
        | ForumError::TopicLocked
        | ForumError::TopicDeleted
        | ForumError::TopicRestoreUnavailable(_)
        | ForumError::ReplyDeleted
        | ForumError::ReplyRestoreUnavailable(_)
        | ForumError::InternalVotingDisabled
        | ForumError::InvalidTopicTransition(_)
        | ForumError::InvalidReplyTransition(_) => HttpError::new(
            StatusCode::CONFLICT,
            code,
            "The forum resource state does not allow this operation",
        ),
        ForumError::CapabilityUnavailable { .. } => HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            "A required forum capability is temporarily unavailable",
        )
        .with_retryable(false),
        ForumError::CapabilityFailure { retryable, .. } => {
            let mut err = HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                code,
                "A required forum capability is temporarily unavailable",
            )
            .with_retryable(retryable);
            if retryable {
                err = err.with_retry_after(5);
            }
            err
        }
        ForumError::Validation(msg) => HttpError::bad_request(code, msg),
        ForumError::MentionTargetUnavailable | ForumError::QuoteTargetUnavailable => {
            HttpError::bad_request(code, "The forum relation target is unavailable")
        }
        ForumError::Database(_)
        | ForumError::Internal(_)
        | ForumError::AttachmentRelationInvariant
        | ForumError::AttachmentRelationRevisionExhausted
        | ForumError::SubscriptionRevisionExhausted
        | ForumError::TopicCanonicalResolutionConflict(_)
        | ForumError::TopicRouteResolutionConflict
        | ForumError::CategoryRouteResolutionConflict => HttpError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            code,
            "The forum operation could not be completed",
        ),
    }
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<Router, crate::error::ForumError> {
    let state = ForumHttpRuntime::from_host(runtime)?;
    Ok(Router::new()
        .route(
            "/api/forum/categories",
            get(categories::list_categories).post(categories::create_category),
        )
        .route(
            "/api/forum/categories/tree",
            get(category_tree::get_category_tree),
        )
        .route(
            "/api/forum/categories/reorder",
            axum::routing::put(category_commands::reorder_category_siblings),
        )
        .route(
            "/api/forum/categories/{id}/move",
            axum::routing::put(category_commands::move_category),
        )
        .route(
            "/api/forum/categories/{id}/archive-subtree",
            axum::routing::post(category_lifecycle::archive_category_subtree),
        )
        .route(
            "/api/forum/categories/{id}/restore-subtree",
            axum::routing::post(category_lifecycle::restore_category_subtree),
        )
        .route(
            "/api/forum/categories/{id}/mark-read",
            axum::routing::post(read_state::mark_category_read),
        )
        .route(
            "/api/forum/categories/{id}/topic-policy",
            get(category_policy::get_category_topic_policy)
                .put(category_policy::update_category_topic_policy),
        )
        .route(
            "/api/forum/categories/{id}",
            get(categories::get_category)
                .put(categories::update_category)
                .delete(categories::delete_category),
        )
        .route(
            "/api/forum/categories/{id}/subscription",
            get(subscriptions::get_category_subscription_settings)
                .put(subscriptions::update_category_subscription_settings)
                .post(categories::subscribe_category)
                .delete(categories::unsubscribe_category),
        )
        .route(
            "/api/forum/topics",
            get(topics::list_topics).post(content_commands::create_topic),
        )
        .route(
            "/api/forum/topics/unread",
            get(read_state::list_unread_topics),
        )
        .route(
            "/api/forum/topics/mark-all-read",
            axum::routing::post(read_state::mark_all_topics_read),
        )
        .route(
            "/api/forum/topics/{id}/read-state",
            get(read_state::get_topic_read_state).put(read_state::mark_topic_read),
        )
        .route(
            "/api/forum/topics/{id}",
            get(topics::get_topic)
                .route_layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    topic_redirect::redirect_merged_topic,
                ))
                .put(content_commands::update_topic)
                .delete(topics::delete_topic),
        )
        .route(
            "/api/forum/topics/{id}/restore",
            axum::routing::post(topics::restore_topic),
        )
        .route(
            "/api/forum/quotes/{target_kind}/{target_id}/{revision_id}",
            get(quote_content::get_public_quote_content),
        )
        .route(
            "/api/forum/quotes/{target_kind}/{target_id}/{revision_id}/owner",
            get(quote_content::get_owner_quote_content),
        )
        .route(
            "/api/forum/topics/{id}/quotes",
            axum::routing::put(quote_commands::set_topic_quotes),
        )
        .route(
            "/api/forum/topics/{topic_id}/solution/{reply_id}",
            axum::routing::post(moderation::mark_topic_solution),
        )
        .route(
            "/api/forum/topics/{topic_id}/solution",
            axum::routing::delete(moderation::clear_topic_solution),
        )
        .route(
            "/api/forum/topics/{topic_id}/vote/{value}",
            axum::routing::post(topics::set_topic_vote),
        )
        .route(
            "/api/forum/topics/{topic_id}/vote",
            axum::routing::delete(topics::clear_topic_vote),
        )
        .route(
            "/api/forum/topics/{topic_id}/subscription",
            get(subscriptions::get_topic_subscription_settings)
                .put(subscriptions::update_topic_subscription_settings)
                .post(topics::subscribe_topic)
                .delete(topics::unsubscribe_topic),
        )
        .route(
            "/api/forum/subscription-policy",
            get(subscriptions::get_subscription_policy)
                .put(subscriptions::update_subscription_policy),
        )
        .route(
            "/api/forum/topics/{id}/replies",
            get(replies::list_replies).post(content_commands::create_reply),
        )
        .route(
            "/api/forum/replies/{id}",
            get(replies::get_reply)
                .put(content_commands::update_reply)
                .delete(replies::delete_reply),
        )
        .route(
            "/api/forum/replies/{id}/restore",
            axum::routing::post(replies::restore_reply),
        )
        .route(
            "/api/forum/replies/{id}/quotes",
            axum::routing::put(quote_commands::set_reply_quotes),
        )
        .route(
            "/api/forum/replies/{reply_id}/vote/{value}",
            axum::routing::post(replies::set_reply_vote),
        )
        .route(
            "/api/forum/replies/{reply_id}/vote",
            axum::routing::delete(replies::clear_reply_vote),
        )
        .route(
            "/api/forum/widgets/catalog",
            get(widgets::get_widget_catalog),
        )
        .route(
            "/api/forum/widgets/validate",
            axum::routing::post(widgets::validate_widget_props),
        )
        .route(
            "/api/forum/widgets/preview",
            axum::routing::post(widgets::preview_widget),
        )
        .route(
            "/api/forum/users/{user_id}/stats",
            get(users::get_user_stats),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            enforce_forum_module_enabled,
        ))
        .with_state(state))
}

#[cfg(test)]
mod tests {
    use super::ForumHttpRuntime;
    use super::ensure_forum_module_enabled;
    use crate::ports::taxonomy::NoopForumTaxonomyPort;
    use axum::http::StatusCode;
    use sea_orm::{ConnectionTrait, Database};
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn unavailable_relation_targets_are_safe_client_errors() {
        use crate::ForumError;

        for (error, code) in [
            (
                ForumError::MentionTargetUnavailable,
                "FORUM_MENTION_TARGET_UNAVAILABLE",
            ),
            (
                ForumError::QuoteTargetUnavailable,
                "FORUM_QUOTE_TARGET_UNAVAILABLE",
            ),
        ] {
            let http = super::map_forum_error(error);
            assert_eq!(http.status, StatusCode::BAD_REQUEST);
            assert_eq!(http.code, code);
            assert_eq!(http.message, "The forum relation target is unavailable");
        }
    }

    #[tokio::test]
    async fn static_only_host_settings_remain_readable_but_fail_transactional_admission() {
        use async_trait::async_trait;
        use rustok_api::{
            HostRuntimeContext, PortError, SharedStaticModuleSettingsReader,
            StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
        };
        use sea_orm::TransactionTrait;

        struct ReadOnlySettings;
        #[async_trait]
        impl StaticModuleSettingsReader for ReadOnlySettings {
            async fn settings(
                &self,
                _tenant: Uuid,
                _slug: &str,
            ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
                Ok(Some(StaticModuleSettingsSnapshot {
                    enabled: Some(true),
                    settings: serde_json::json!({"max_edit_window_minutes": 10}),
                }))
            }
        }
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let event_bus = rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        ));
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(event_bus)
            .with_shared_value(SharedStaticModuleSettingsReader(Arc::new(ReadOnlySettings)));
        let runtime = ForumHttpRuntime::from_host(&host).unwrap();
        let tenant = Uuid::new_v4();
        assert_eq!(
            runtime
                .settings_providers
                .module_settings(tenant)
                .await
                .unwrap()
                .max_edit_window_minutes,
            10
        );
        let txn = db.begin().await.unwrap();
        let error = runtime
            .settings_providers
            .module_settings_in_tx(&txn, tenant)
            .await
            .unwrap_err();
        assert_eq!(
            error.stable_code(),
            "FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE"
        );
        let http = super::map_forum_error(error);
        assert_eq!(http.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(http.code, "FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE");
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn transaction_only_host_settings_cannot_be_erased_into_defaults() {
        use async_trait::async_trait;
        use rustok_api::{
            HostRuntimeContext, PortError, SharedStaticModuleSettingsTransactionReader,
            StaticModuleSettingsSnapshot, StaticModuleSettingsTransactionReader,
        };
        use sea_orm::{DatabaseTransaction, TransactionTrait};

        struct TransactionOnlySettings;
        #[async_trait]
        impl StaticModuleSettingsTransactionReader for TransactionOnlySettings {
            async fn settings_in_tx(
                &self,
                _txn: &DatabaseTransaction,
                _tenant: Uuid,
                _slug: &str,
            ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
                panic!("an incomplete host must be rejected before reading settings");
            }
        }
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let event_bus = rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        ));
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(event_bus)
            .with_shared_value(SharedStaticModuleSettingsTransactionReader(Arc::new(
                TransactionOnlySettings,
            )));
        let runtime = ForumHttpRuntime::from_host(&host).unwrap();
        let tenant = Uuid::new_v4();
        assert_eq!(
            runtime
                .settings_providers
                .module_settings(tenant)
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_STATIC_SETTINGS_UNAVAILABLE"
        );
        let txn = db.begin().await.unwrap();
        let error = runtime
            .settings_providers
            .module_settings_in_tx(&txn, tenant)
            .await
            .unwrap_err();
        let http = super::map_forum_error(error);
        assert_eq!(http.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(http.code, "FORUM_STATIC_SETTINGS_UNAVAILABLE");
        txn.rollback().await.unwrap();
    }

    async fn runtime_with_module_table() -> ForumHttpRuntime {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("Forum HTTP lifecycle evidence DB should connect");
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (             allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL,             module_slug TEXT NOT NULL,             enabled INTEGER NOT NULL,             settings TEXT NOT NULL DEFAULT '{}',             PRIMARY KEY (tenant_id, module_slug))",
        )
        .await
        .expect("tenant module evidence table should exist");

        let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        ));

        ForumHttpRuntime {
            flex_runtime: None,
            db,
            event_bus,
            audience_facts: None,
            posting_policy_facts: None,
            mention_reader: None,
            settings_providers: crate::ForumSettingsProviders::default(),
            taxonomy_port: Arc::new(NoopForumTaxonomyPort),
            channel_availability: Default::default(),
        }
    }

    #[tokio::test]
    async fn forum_rest_lifecycle_gate_rejects_disabled_tenant() {
        let runtime = runtime_with_module_table().await;
        let tenant_id = Uuid::new_v4();
        runtime
            .db_clone()
            .execute_unprepared(&format!(
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES ('{tenant_id}', 'forum', 0)"
            ))
            .await
            .expect("disabled Forum row should insert");

        let error = ensure_forum_module_enabled(&runtime, tenant_id)
            .await
            .expect_err("disabled Forum must reject REST admission");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code, "MODULE_NOT_ENABLED");
    }

    #[tokio::test]
    async fn forum_rest_lifecycle_gate_rejects_missing_tenant_module() {
        let runtime = runtime_with_module_table().await;
        let error = ensure_forum_module_enabled(&runtime, Uuid::new_v4())
            .await
            .expect_err("missing Forum lifecycle state must fail closed");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code, "MODULE_NOT_ENABLED");
    }

    #[tokio::test]
    async fn forum_rest_lifecycle_gate_does_not_cross_tenant() {
        let runtime = runtime_with_module_table().await;
        let enabled_tenant_id = Uuid::new_v4();
        let requested_tenant_id = Uuid::new_v4();
        runtime
            .db_clone()
            .execute_unprepared(&format!(
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES ('{enabled_tenant_id}', 'forum', 1)"
            ))
            .await
            .expect("enabled Forum row should insert");

        let error = ensure_forum_module_enabled(&runtime, requested_tenant_id)
            .await
            .expect_err("Forum lifecycle state must remain tenant-scoped");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code, "MODULE_NOT_ENABLED");
    }

    #[tokio::test]
    async fn forum_rest_lifecycle_gate_maps_storage_failure_to_generic_500() {
        let runtime = {
            let db = Database::connect("sqlite::memory:")
                .await
                .expect("Forum HTTP lifecycle failure DB should connect");
            let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
                rustok_outbox::OutboxTransport::new(db.clone()),
            ));
            ForumHttpRuntime {
                flex_runtime: None,
                db,
                event_bus,
                audience_facts: None,
                posting_policy_facts: None,
                mention_reader: None,
                settings_providers: crate::ForumSettingsProviders::default(),
                taxonomy_port: Arc::new(NoopForumTaxonomyPort),
                channel_availability: Default::default(),
            }
        };

        let error = ensure_forum_module_enabled(&runtime, Uuid::new_v4())
            .await
            .expect_err("missing lifecycle table must fail closed");
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(error.code, "internal_error");
        assert_eq!(error.message, "The Forum operation could not be completed");
    }

    #[tokio::test]
    async fn forum_rest_lifecycle_gate_accepts_enabled_tenant() {
        let runtime = runtime_with_module_table().await;
        let tenant_id = Uuid::new_v4();
        runtime
            .db_clone()
            .execute_unprepared(&format!(
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES ('{tenant_id}', 'forum', 1)"
            ))
            .await
            .expect("enabled Forum row should insert");

        ensure_forum_module_enabled(&runtime, tenant_id)
            .await
            .expect("enabled Forum should admit REST dispatch");
    }
}
