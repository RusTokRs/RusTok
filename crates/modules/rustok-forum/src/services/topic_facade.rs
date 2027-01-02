use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, QueryFilter, QueryOrder, QuerySelect,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource, StorageScope};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::{
    CreateTopicCommandInput, CreateTopicInput, ListTopicsFilter, TopicListItem, TopicPage,
    TopicResponse, UpdateTopicCommandInput, UpdateTopicInput,
};
use crate::entities::{forum_topic, forum_topic_tag};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::TopicStatus;

use super::engagement_mode::ForumSettingsProviders;
use super::pending_visibility::can_read_non_public;
use super::rbac::enforce_scope;
use super::topic_canonical_resolution::{
    ForumTopicCanonicalResolution, ForumTopicCanonicalResolutionService,
};
use super::topic_create_audience_authorization::ForumTopicCreateAudienceAuthorizationService;
use super::topic_owner;
use super::topic_route::{ForumTopicSlugRenameResult, RenameForumTopicSlugInput};
use super::topic_visibility::{ForumTopicVisibilityScope, ForumTopicVisibilityService};

/// Public topic owner facade.
///
/// The facade exposes only explicit domain operations. Persistence helpers stay
/// crate-private and the public type never dereferences into the raw service.
pub struct TopicService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    inner: topic_owner::TopicService,
    create_audience: ForumTopicCreateAudienceAuthorizationService,
}

impl TopicService {
    /// Read Forum-owned assignments for an already-admitted content conversion.
    pub async fn load_conversion_tag_terms_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<Vec<Uuid>> {
        Ok(storage
            .rows::<forum_topic_tag::Entity>()
            .filter(forum_topic_tag::Column::TopicId.eq(topic_id))
            .select_only()
            .column(forum_topic_tag::Column::TermId)
            .order_by_asc(forum_topic_tag::Column::CreatedAt)
            .into_tuple()
            .all(txn)
            .await?)
    }

    /// Initialize assignments on a topic inserted by the converting command.
    /// Taxonomy owns the supplied term identities. The caller owns commit.
    pub async fn initialize_conversion_tag_terms_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        term_ids: Vec<Uuid>,
    ) -> ForumResult<()> {
        super::topic::lock_live_topic_rows_in_tx(txn, storage, &[topic_id]).await?;
        super::topic_tag_lock::lock_topic_tag_scopes_in_tx(txn, storage, &[topic_id]).await?;
        if storage
            .rows::<forum_topic_tag::Entity>()
            .filter(forum_topic_tag::Column::TopicId.eq(topic_id))
            .select_only()
            .column(forum_topic_tag::Column::Id)
            .into_tuple::<Uuid>()
            .one(txn)
            .await?
            .is_some()
        {
            return Err(ForumError::Validation(
                "Forum conversion tags are already initialized".to_owned(),
            ));
        }
        super::topic::TopicService::insert_topic_tag_terms_in_tx(
            txn,
            storage,
            topic_id,
            term_ids,
            chrono::Utc::now().into(),
        )
        .await
    }

    pub fn with_list_publication(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.inner = self.inner.with_list_publication(policy);
        self
    }

    pub fn with_flex_runtime(mut self, runtime: Option<crate::ForumTopicFlexRuntime>) -> Self {
        self.inner = self.inner.with_flex_runtime(runtime);
        self
    }

    pub(super) fn event_bus(&self) -> &TransactionalEventBus {
        self.inner.event_bus()
    }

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

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ports::taxonomy::ForumTaxonomyPort>,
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
            inner: topic_owner::TopicService::new(db.clone(), event_bus)
                .with_quote_audience_facts(facts_port.clone()),
            create_audience: ForumTopicCreateAudienceAuthorizationService::new(
                db.clone(),
                facts_port,
            ),
            db,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    #[instrument(skip_all)]
    pub async fn create(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        input: CreateTopicInput,
    ) -> ForumResult<TopicResponse> {
        self.create_command_with_optional_audience_context(storage, security, None, input.into())
            .await
    }

    #[instrument(skip_all)]
    pub async fn create_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        input: CreateTopicInput,
    ) -> ForumResult<TopicResponse> {
        self.create_command_with_optional_audience_context(
            storage,
            security,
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
        input: CreateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        self.create_command_with_optional_audience_context(storage, security, None, input)
            .await
    }

    #[instrument(skip_all)]
    pub async fn create_command_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        input: CreateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        self.create_command_with_optional_audience_context(storage, security, Some(context), input)
            .await
    }

    async fn create_command_with_optional_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: Option<PortContext>,
        input: CreateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        let response = self
            .inner
            .create_with_audience_authorization(
                storage,
                security,
                context,
                input,
                &self.create_audience,
            )
            .await?;
        require_localized_topic_response(response)
    }

    pub async fn resolve_canonical_topic(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
    ) -> ForumResult<ForumTopicCanonicalResolution> {
        self.resolve_canonical_topic_for_security(storage, &security, topic_id)
            .await
    }

    async fn resolve_canonical_topic_for_security(
        &self,
        storage: StorageScope,
        security: &SecurityContext,
        topic_id: Uuid,
    ) -> ForumResult<ForumTopicCanonicalResolution> {
        enforce_scope(security, Resource::ForumTopics, Action::Read)?;
        let resolution = ForumTopicCanonicalResolutionService::new(self.db.clone())
            .resolve_unchecked(storage, topic_id)
            .await?;
        let visible = ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_topic_category_visible_to_viewer(
                storage,
                resolution.canonical_topic_id,
                !security.is_public_read(),
            )
            .await?;
        if !visible {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok(resolution)
    }

    pub async fn get(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
    ) -> ForumResult<TopicResponse> {
        self.get_with_locale_fallback(storage, security, topic_id, locale, None)
            .await
    }

    pub async fn get_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicResponse> {
        self.get_with_canonical_resolution_and_locale_fallback(
            storage,
            security,
            topic_id,
            locale,
            fallback_locale,
        )
        .await
        .map(|(_, topic)| topic)
    }

    pub async fn get_with_canonical_resolution_and_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(ForumTopicCanonicalResolution, TopicResponse)> {
        let resolution = self
            .resolve_canonical_topic_for_security(storage, &security, topic_id)
            .await?;
        let response = self
            .inner
            .get_with_locale_fallback(
                storage,
                security.clone(),
                resolution.canonical_topic_id,
                locale,
                fallback_locale,
            )
            .await?;
        if matches!(
            response.status.as_str(),
            status if status == TopicStatus::Pending.to_string()
                || status == TopicStatus::Archived.to_string()
        ) && !can_read_non_public(&security, Resource::ForumTopics, response.author_id)
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok((resolution, require_localized_topic_response(response)?))
    }

    pub(crate) async fn list_widget_preview_owner_visible(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        visibility: &super::topic_audience_visibility::ForumTopicAudienceVisibilityService,
        query: super::topic::WidgetTopicListQuery<'_>,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(Vec<TopicListItem>, u64)> {
        self.inner
            .list_widget_preview_owner_visible(
                storage,
                security,
                context,
                visibility,
                query,
                fallback_locale,
            )
            .await
    }

    pub async fn get_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<Option<TopicResponse>> {
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            !security.is_public_read(),
        )?;

        let resolution = match self
            .resolve_canonical_topic_for_security(storage, &security, topic_id)
            .await
        {
            Ok(resolution) => resolution,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let topic = match self
            .inner
            .get_with_locale_fallback(
                storage,
                security,
                resolution.canonical_topic_id,
                locale,
                fallback_locale,
            )
            .await
        {
            Ok(topic) => require_localized_topic_response(topic)?,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if !ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_topic_visible(storage, resolution.canonical_topic_id, &scope)
            .await?
        {
            return Ok(None);
        }
        Ok(Some(topic))
    }

    #[instrument(skip_all)]
    pub async fn update(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: UpdateTopicInput,
    ) -> ForumResult<TopicResponse> {
        self.update_command(storage, topic_id, security, input.into())
            .await
    }

    #[instrument(skip_all)]
    pub async fn update_command(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: UpdateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        let response = self
            .inner
            .update_command(storage, topic_id, security, input)
            .await?;
        require_localized_topic_response(response)
    }

    pub async fn rename_slug(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: RenameForumTopicSlugInput,
    ) -> ForumResult<ForumTopicSlugRenameResult> {
        self.inner
            .rename_slug(storage, topic_id, security, input)
            .await
    }

    #[instrument(skip_all)]
    pub async fn delete(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.inner.delete(storage, topic_id, security).await
    }

    pub async fn restore(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.inner.restore(storage, topic_id, security).await
    }

    pub async fn list(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: ListTopicsFilter,
    ) -> ForumResult<TopicPage<TopicListItem>> {
        self.list_with_locale_fallback(storage, security, filter, None)
            .await
    }

    pub async fn list_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicPage<TopicListItem>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let visibility = ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone());
        let hidden_category_ids = visibility
            .hidden_category_ids_for_viewer(storage, !security.is_public_read())
            .await?;
        let page = self
            .inner
            .list_with_locale_fallback_and_hidden_categories(
                storage,
                security,
                filter,
                fallback_locale,
                &hidden_category_ids,
            )
            .await?;
        require_localized_topic_page(page)
    }

    pub async fn list_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<TopicPage<TopicListItem>> {
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            !security.is_public_read(),
        )?;
        let visibility = ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone());
        let hidden_category_ids = visibility
            .hidden_category_ids_for_scope(storage, &scope)
            .await?;
        let page = self
            .inner
            .list_storefront_visible_with_locale_fallback_and_hidden_categories(
                storage,
                security,
                filter,
                fallback_locale,
                scope.channel_slug(),
                &hidden_category_ids,
            )
            .await?;
        let candidate_ids = page.items.iter().map(|topic| topic.id).collect::<Vec<_>>();
        let visible_ids = visibility
            .filter_visible_topic_ids(storage, &candidate_ids, &scope)
            .await?;
        if visible_ids != candidate_ids {
            return Err(ForumError::Internal(rustok_core::Error::External(
                "Forum storefront topic selection diverged from the owner visibility scope"
                    .to_string(),
            )));
        }
        require_localized_topic_page(page)
    }

    pub(crate) async fn find_topic_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        topic_owner::TopicService::find_topic_in_tx(txn, storage, topic_id).await
    }

    /// Read attached values through the owner without exposing private models.
    pub async fn read_flex_attached_values_on(
        db: &DatabaseTransaction,
        port: &dyn flex_ports::FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> Result<Option<serde_json::Value>, rustok_core::field_schema::FlexError> {
        super::topic::TopicService::read_flex_attached_values_on(
            db,
            port,
            storage,
            topic_id,
            preferred_locale,
            tenant_default_locale,
        )
        .await
    }

    /// Embedded Flex command; the caller retains its admitted transaction.
    /// No private persistence model or storage lock crosses the owner facade.
    pub async fn update_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn flex_ports::FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        payload: Option<serde_json::Value>,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        super::topic::TopicService::update_flex_attached_values_in_tx(
            txn, port, storage, topic_id, locale, payload,
        )
        .await
    }

    /// Embedded Flex clear command in the caller's admitted transaction.
    pub async fn delete_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn flex_ports::FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        super::topic::TopicService::delete_flex_attached_values_in_tx(txn, port, storage, topic_id)
            .await
    }

    pub(crate) async fn find_topic_for_update_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        topic_owner::TopicService::find_topic_for_update_in_tx(txn, storage, topic_id).await
    }

    pub(crate) async fn adjust_reply_count_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        delta: i32,
    ) -> ForumResult<forum_topic::Model> {
        topic_owner::TopicService::adjust_reply_count_in_tx(txn, storage, topic_id, delta).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_pinned_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        is_pinned: bool,
    ) -> ForumResult<()> {
        topic_owner::TopicService::set_pinned_in_tx(txn, storage, topic_id, is_pinned).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_locked_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        is_locked: bool,
    ) -> ForumResult<()> {
        topic_owner::TopicService::set_locked_in_tx(txn, storage, topic_id, is_locked).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_status_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        status: TopicStatus,
    ) -> ForumResult<()> {
        topic_owner::TopicService::set_status_in_tx(txn, storage, topic_id, status).await
    }
}

fn require_localized_topic_response(response: TopicResponse) -> ForumResult<TopicResponse> {
    if response.available_locales.is_empty() || response.title.is_empty() {
        return Err(ForumError::Validation(format!(
            "Topic {} has no localized translation",
            response.id
        )));
    }
    Ok(response)
}

fn require_localized_topic_page(
    page: TopicPage<TopicListItem>,
) -> ForumResult<TopicPage<TopicListItem>> {
    let TopicPage { items, next_cursor } = page;
    if let Some(item) = items
        .iter()
        .find(|item| item.available_locales.is_empty() || item.title.is_empty())
    {
        return Err(ForumError::Validation(format!(
            "Topic {} has no localized translation",
            item.id
        )));
    }
    Ok(TopicPage { items, next_cursor })
}

impl TopicService {
    pub const MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS: usize =
        super::topic::TopicService::MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS;

    pub async fn available_locales_for_topics(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        if security.is_public_read() {
            return Err(ForumError::forbidden(
                "Forum topic locale enumeration requires an authenticated operator context",
            ));
        }
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        self.inner
            .available_locales_for_topics(storage, security, topic_ids)
            .await
    }
}
