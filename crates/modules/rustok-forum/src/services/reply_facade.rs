use sea_orm::{DatabaseConnection, DatabaseTransaction};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource, StorageScope};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::{
    CreateReplyCommandInput, CreateReplyInput, ListRepliesFilter, ReplyListItem, ReplyPage,
    ReplyResponse, UpdateReplyCommandInput, UpdateReplyInput,
};
use crate::entities::forum_reply;
use crate::error::{ForumError, ForumResult};
use crate::state_machine::ReplyStatus;

use super::engagement_mode::ForumSettingsProviders;
use super::rbac::{DeleteSnapshotReason, enforce_scope};
use super::reply_create_audience_authorization::ForumReplyCreateAudienceAuthorizationService;
use super::reply_owner;
use super::topic_visibility::ForumTopicVisibilityService;

/// Public reply owner facade.
///
/// The facade exposes only explicit domain operations. Persistence helpers stay
/// crate-private and the public type never dereferences into the raw service.
pub struct ReplyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    inner: reply_owner::ReplyService,
    create_audience: ForumReplyCreateAudienceAuthorizationService,
}

impl ReplyService {
    pub(super) fn event_bus(&self) -> &TransactionalEventBus {
        self.inner.event_bus()
    }

    pub const MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS: usize =
        reply_owner::ReplyService::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS;

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self::with_optional_audience_facts(db, event_bus, None)
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts_port: SharedForumAudienceFactsPort,
    ) -> Self {
        Self::with_optional_audience_facts(db, event_bus, Some(facts_port))
    }

    pub fn with_mention_reader(mut self, reader: Option<crate::SharedForumMentionReader>) -> Self {
        self.inner = self.inner.with_mention_reader(reader);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.inner = self.inner.with_settings_providers(settings);
        self
    }

    /// Request context for new quote admission on edit commands.
    pub fn with_quote_audience_context(mut self, context: PortContext) -> Self {
        self.inner = self.inner.with_quote_audience_context(context);
        self
    }

    pub fn with_posting_policy_facts(
        mut self,
        composer: crate::SharedForumPostingPolicyFactsComposer,
    ) -> Self {
        self.inner = self.inner.with_posting_policy_facts(composer);
        self
    }

    pub(crate) fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.inner = self.inner.with_publication_locales(policy);
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.inner = self.inner.with_taxonomy_port(port.clone());
        self.create_audience = self.create_audience.with_taxonomy_port(port.clone());
        self.taxonomy_port = port;
        self
    }

    fn with_optional_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts_port: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            inner: reply_owner::ReplyService::new(db.clone(), event_bus)
                .with_quote_audience_facts(facts_port.clone()),
            create_audience: ForumReplyCreateAudienceAuthorizationService::new(
                db.clone(),
                facts_port,
            ),
            db,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub async fn available_locales_for_replies(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        if security.is_public_read() {
            return Err(ForumError::forbidden(
                "Forum reply locale enumeration requires an authenticated operator context",
            ));
        }
        enforce_scope(&security, Resource::ForumReplies, Action::Manage)?;
        self.inner
            .available_locales_for_replies(storage, security, reply_ids)
            .await
    }

    #[instrument(skip_all)]
    pub async fn create(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        input: CreateReplyInput,
    ) -> ForumResult<ReplyResponse> {
        self.create_command_with_optional_audience_context(
            storage,
            security,
            topic_id,
            None,
            input.into(),
        )
        .await
    }

    #[instrument(skip_all)]
    pub async fn create_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        context: PortContext,
        input: CreateReplyInput,
    ) -> ForumResult<ReplyResponse> {
        self.create_command_with_optional_audience_context(
            storage,
            security,
            topic_id,
            Some(context),
            input.into(),
        )
        .await
    }

    #[instrument(skip_all)]
    pub async fn create_command(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        input: CreateReplyCommandInput,
    ) -> ForumResult<ReplyResponse> {
        self.create_command_with_optional_audience_context(storage, security, topic_id, None, input)
            .await
    }

    #[instrument(skip_all)]
    pub async fn create_command_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        context: PortContext,
        input: CreateReplyCommandInput,
    ) -> ForumResult<ReplyResponse> {
        self.create_command_with_optional_audience_context(
            storage,
            security,
            topic_id,
            Some(context),
            input,
        )
        .await
    }

    async fn create_command_with_optional_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        context: Option<PortContext>,
        input: CreateReplyCommandInput,
    ) -> ForumResult<ReplyResponse> {
        let response = self
            .inner
            .create_command_with_audience_authorization(
                storage,
                security,
                topic_id,
                context,
                input,
                &self.create_audience,
            )
            .await?;
        require_localized_reply_response(response)
    }

    pub async fn get(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_id: Uuid,
        locale: &str,
    ) -> ForumResult<ReplyResponse> {
        self.get_with_locale_fallback(storage, security, reply_id, locale, None)
            .await
    }

    pub async fn get_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyResponse> {
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let reply = self.inner.find_reply(storage, reply_id).await?;
        if !self
            .topic_category_is_visible(storage, reply.topic_id, &security)
            .await?
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        let response = self
            .inner
            .get_with_locale_fallback(storage, security, reply_id, locale, fallback_locale)
            .await?;
        if response.topic_id != reply.topic_id {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        require_localized_reply_response(response)
    }

    #[instrument(skip_all)]
    pub async fn update(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        security: SecurityContext,
        input: UpdateReplyInput,
    ) -> ForumResult<ReplyResponse> {
        self.update_command(storage, reply_id, security, input.into())
            .await
    }

    #[instrument(skip_all)]
    pub async fn update_command(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        security: SecurityContext,
        input: UpdateReplyCommandInput,
    ) -> ForumResult<ReplyResponse> {
        let response = self
            .inner
            .update_command(storage, reply_id, security, input)
            .await?;
        require_localized_reply_response(response)
    }

    #[instrument(skip_all)]
    pub async fn delete(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.inner.delete(storage, reply_id, security).await
    }

    pub async fn restore(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.inner.restore(storage, reply_id, security).await
    }

    pub async fn list_for_topic(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
    ) -> ForumResult<ReplyPage<ReplyListItem>> {
        self.list_for_topic_with_locale_fallback(storage, security, topic_id, filter, None)
            .await
    }

    pub async fn list_for_topic_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyPage<ReplyListItem>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        if !self
            .topic_category_is_visible(storage, topic_id, &security)
            .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        let page = self
            .inner
            .list_for_topic_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
            )
            .await?;
        require_localized_reply_list_page(page)
    }

    pub async fn list_response_for_topic_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        self.list_response_for_topic_by_statuses_with_locale_fallback(
            storage,
            security,
            topic_id,
            filter,
            fallback_locale,
            None,
        )
        .await
    }

    pub async fn list_response_for_topic_by_statuses_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        if !self
            .topic_category_is_visible(storage, topic_id, &security)
            .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        let page = self
            .inner
            .list_response_for_topic_by_statuses_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
                statuses,
            )
            .await?;
        require_localized_reply_response_page(page)
    }

    async fn topic_category_is_visible(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: &SecurityContext,
    ) -> ForumResult<bool> {
        if !security.is_public_read() {
            return Ok(true);
        }
        ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_topic_category_visible_to_viewer(storage, topic_id, false)
            .await
    }

    pub(crate) async fn find_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        self.inner.find_reply(storage, reply_id).await
    }

    pub(crate) async fn find_reply_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        reply_owner::ReplyService::find_reply_in_tx(txn, storage, reply_id).await
    }

    pub(crate) async fn find_reply_for_update_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        reply_owner::ReplyService::find_reply_for_update_in_tx(txn, storage, reply_id).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_status_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
        status: ReplyStatus,
    ) -> ForumResult<forum_reply::Model> {
        reply_owner::ReplyService::set_status_in_tx(txn, storage, reply_id, status).await
    }

    pub(crate) async fn remove_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
        reason: DeleteSnapshotReason,
    ) -> ForumResult<reply_owner::ReplyRemovalOutcome> {
        reply_owner::ReplyService::remove_in_tx(txn, storage, reply_id, reason).await
    }
}

fn require_localized_reply_response(response: ReplyResponse) -> ForumResult<ReplyResponse> {
    if response.content.document.content.is_empty() {
        return Err(ForumError::Validation(format!(
            "Reply {} has no localized body",
            response.id
        )));
    }
    Ok(response)
}

fn require_localized_reply_list_page(
    page: ReplyPage<ReplyListItem>,
) -> ForumResult<ReplyPage<ReplyListItem>> {
    if let Some(item) = page
        .items
        .iter()
        .find(|item| item.content_preview.is_empty())
    {
        return Err(ForumError::Validation(format!(
            "Reply {} has no localized body",
            item.id
        )));
    }
    Ok(page)
}

fn require_localized_reply_response_page(
    page: ReplyPage<ReplyResponse>,
) -> ForumResult<ReplyPage<ReplyResponse>> {
    if let Some(item) = page
        .items
        .iter()
        .find(|item| item.content.document.content.is_empty())
    {
        return Err(ForumError::Validation(format!(
            "Reply {} has no localized body",
            item.id
        )));
    }
    Ok(page)
}
