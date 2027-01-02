use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use rustok_api::{Action, PortActorKind, PortContext, PortError, Resource};
use rustok_core::{SecurityActorKind, SecurityContext};
use rustok_media_ports::{
    MediaAssetReadPort, MediaAssetReferenceInput, MediaAssetWritePort, MediaOwnReadyImageProvider,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use sha2::{Digest, Sha256};
use tracing::{error, instrument};
use uuid::Uuid;

use crate::attachment_relation::{
    ForumAttachmentRelationAdmissionError, ForumAttachmentRelationAdmissionRequest,
    ForumAttachmentRelationInput, ForumAttachmentRelationPreparer, ForumAttachmentRelationRecord,
    ForumAttachmentRelationRevision, ForumAttachmentRelationSet, ForumAttachmentUsage,
    ForumContentTarget, ForumContentTargetKind,
};
use crate::entities::{
    forum_attachment_relation, forum_attachment_relation_head, forum_reply, forum_topic,
    forum_topic_translation,
};
use crate::error::{ForumError, ForumResult};

/// Verified host composition for an author editing exactly one topic cover.
pub struct ForumTopicCoverScope {
    pub security: SecurityContext,
    pub context: PortContext,
    pub settings: crate::ForumSettingsProviders,
    pub audience_facts: Option<crate::SharedForumAudienceFactsPort>,
    pub taxonomy: Arc<dyn crate::ForumTaxonomyPort>,
    pub own_images: Option<MediaOwnReadyImageProvider>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumTopicCoverSnapshot {
    pub media_id: Option<Uuid>,
    pub source_revision: u64,
    pub relation_revision: ForumAttachmentRelationRevision,
}

#[derive(Debug, Clone, Copy)]
pub struct ForumTopicCoverEdit {
    pub media_id: Option<Uuid>,
    pub expected_source_revision: u64,
    pub expected_relation_revision: ForumAttachmentRelationRevision,
}

const FORUM_MEDIA_OWNER_MODULE: &str = "forum";
const FORUM_ATTACHMENT_REFERENCE_PREFIX: &str = "rustok:forum:attachment-reference";

pub struct ForumAttachmentRelationService {
    db: DatabaseConnection,
    media: Arc<dyn MediaAssetWritePort>,
    cover_images: Option<Arc<dyn MediaAssetReadPort>>,
    preparer: ForumAttachmentRelationPreparer,
}

impl ForumAttachmentRelationService {
    pub fn new(db: DatabaseConnection, media: Arc<dyn MediaAssetWritePort>) -> Self {
        Self {
            db,
            media,
            cover_images: None,
            preparer: ForumAttachmentRelationPreparer,
        }
    }

    /// Cover writes require the selected Media read owner in addition to its
    /// retention port. Generic attachment callers need not configure it.
    pub fn with_cover_images(mut self, media: Arc<dyn MediaAssetReadPort>) -> Self {
        self.cover_images = Some(media);
        self
    }

    #[instrument(skip(self))]
    pub async fn get_attachment_relations(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        locale: &str,
    ) -> ForumResult<ForumAttachmentRelationSet> {
        validate_context_target(tenant_id, target)?;
        let locale = normalize_locale(locale)?;
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
        }
        let head = self.load_head(&txn, tenant_id, target, &locale).await?;
        let result = match head {
            Some(head) => self.load_relation_set_from_head(&txn, head).await,
            None => Ok(empty_relation_set(tenant_id, target, locale)),
        };
        match txn.commit().await {
            Ok(()) => result,
            Err(error) => Err(ForumError::Database(error)),
        }
    }

    pub fn topic_cover_editor_from_host(
        host: &rustok_api::HostRuntimeContext,
        security: SecurityContext,
        context: PortContext,
        taxonomy: Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Option<(Self, ForumTopicCoverScope)> {
        let media = host.shared_get::<rustok_media_ports::MediaAssetPorts>()?;
        let settings = crate::ForumSettingsProviders::from_optional_readers(
            host.shared_get::<rustok_api::SharedStaticModuleSettingsReader>(),
            host.shared_get::<rustok_api::SharedStaticModuleSettingsTransactionReader>(),
        );
        Some((
            Self::new(host.db_clone(), media.write()).with_cover_images(media.read()),
            ForumTopicCoverScope {
                security,
                context,
                settings,
                audience_facts: host.shared_get::<crate::SharedForumAudienceFactsPort>(),
                taxonomy,
                own_images: host.shared_get::<MediaOwnReadyImageProvider>(),
            },
        ))
    }

    pub fn can_manage_cover_as_author(
        tenant_id: Uuid,
        topic: &crate::TopicResponse,
        auth: Option<&rustok_api::AuthContext>,
    ) -> bool {
        !topic.is_deleted
            && !topic.is_locked
            && topic.status != crate::state_machine::TopicStatus::Archived.as_str()
            && auth.is_some_and(|auth| {
                auth.tenant_id == tenant_id
                    && auth.is_human_user_principal()
                    && Some(auth.user_id) == topic.author_id
                    && super::rbac::enforce_owned_scope(
                        &SecurityContext::from_permission_snapshot(
                            Some(auth.user_id),
                            &auth.permissions,
                        ),
                        Resource::ForumTopics,
                        Action::Update,
                        topic.author_id,
                    )
                    .is_ok()
            })
    }

    pub async fn topic_cover_snapshot(
        &self,
        scope: &ForumTopicCoverScope,
        topic_id: Uuid,
        locale: &str,
    ) -> ForumResult<ForumTopicCoverSnapshot> {
        let (set, source_revision) = self.author_cover_state(scope, topic_id, locale).await?;
        Ok(cover_snapshot(&set, source_revision))
    }

    pub async fn set_topic_cover(
        &self,
        scope: &ForumTopicCoverScope,
        topic_id: Uuid,
        locale: &str,
        edit: ForumTopicCoverEdit,
    ) -> ForumResult<ForumTopicCoverSnapshot> {
        let (set, source_revision) = self.author_cover_state(scope, topic_id, locale).await?;
        if source_revision != edit.expected_source_revision {
            return Err(ForumError::AttachmentSourceRevisionConflict {
                expected: edit.expected_source_revision,
                current: source_revision,
            });
        }
        if set.relation_revision != edit.expected_relation_revision {
            return Err(ForumError::RelationRevisionConflict);
        }
        let snapshot = cover_snapshot(&set, source_revision);
        if snapshot.media_id == edit.media_id {
            return Ok(snapshot);
        }
        if let Some(media_id) = edit.media_id {
            let provider = scope.own_images.as_ref().ok_or_else(|| {
                ForumError::capability_unavailable("media", "FORUM_OWN_IMAGES_UNAVAILABLE")
            })?;
            let image = provider
                .0
                .get_own_ready_image(scope.context.clone(), media_id)
                .await
                .map_err(media_port_error)?;
            if image.id != media_id
                || image.tenant_id != set.tenant_id
                || image.uploaded_by != scope.security.user_id
                || !image.mime_type.starts_with("image/")
            {
                return Err(ForumError::Validation(
                    "Forum topic cover must be an owned ready image".to_string(),
                ));
            }
        }
        let mut attachments = set
            .attachments
            .iter()
            .filter(|relation| relation.usage != ForumAttachmentUsage::TopicCover)
            .map(|relation| ForumAttachmentRelationInput {
                media_id: relation.media_id,
                usage: relation.usage,
                position: relation.position,
                caption: relation.caption.clone(),
            })
            .collect::<Vec<_>>();
        if let Some(media_id) = edit.media_id {
            attachments.push(ForumAttachmentRelationInput {
                media_id,
                usage: ForumAttachmentUsage::TopicCover,
                position: attachments.len() as u16,
                caption: None,
            });
        }
        let committed = self
            .replace_attachment_relations_guarded(
                scope.context.clone(),
                ForumAttachmentRelationAdmissionRequest {
                    tenant_id: set.tenant_id,
                    target: set.target,
                    source_revision,
                    locale: set.locale,
                    expected_relation_revision: edit.expected_relation_revision,
                    attachments,
                },
                Some(scope),
            )
            .await?;
        Ok(cover_snapshot(&committed, source_revision))
    }

    async fn author_cover_state(
        &self,
        scope: &ForumTopicCoverScope,
        topic_id: Uuid,
        locale: &str,
    ) -> ForumResult<(ForumAttachmentRelationSet, u64)> {
        let tenant_id = parse_context_tenant(&scope.context)?;
        let target = ForumContentTarget::topic(topic_id);
        let locale = normalize_locale(locale)?;
        if normalize_locale(&scope.context.locale)? != locale {
            return Err(ForumError::Validation(
                "Topic cover locale does not match the caller context".to_string(),
            ));
        }
        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, tenant_id).await?;
        self.admit_cover_author_in_tx(&txn, scope, tenant_id, target, &locale)
            .await?;
        let revision = crate::services::revision::RevisionService::current_topic_revision_in(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        let set = match self.load_head(&txn, tenant_id, target, &locale).await? {
            Some(head) => self.load_relation_set_from_head(&txn, head).await?,
            None => empty_relation_set(tenant_id, target, locale),
        };
        txn.commit().await?;
        Ok((set, revision))
    }

    async fn admit_cover_author_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: &ForumTopicCoverScope,
        tenant_id: Uuid,
        target: ForumContentTarget,
        locale: &str,
    ) -> ForumResult<()> {
        if target.kind() != ForumContentTargetKind::Topic
            || scope.security.actor_kind != SecurityActorKind::User
            || scope.context.actor.kind != PortActorKind::User
            || Uuid::parse_str(&scope.context.actor.id).ok() != scope.security.user_id
            || parse_context_tenant(&scope.context)? != tenant_id
            || scope.security.user_id.is_none()
        {
            return Err(ForumError::forbidden(
                "Topic cover requires a human topic author",
            ));
        }
        let query = forum_topic::Entity::find_by_id(target.id())
            .filter(forum_topic::Column::TenantId.eq(tenant_id));
        let query = if txn.get_database_backend() == DatabaseBackend::Postgres {
            query.lock_exclusive()
        } else {
            query
        };
        let topic = query
            .one(txn)
            .await?
            .filter(|topic| topic.author_id == scope.security.user_id)
            .ok_or(ForumError::TopicNotFound(target.id()))?;
        super::rbac::enforce_owned_scope(
            &scope.security,
            Resource::ForumTopics,
            Action::Update,
            topic.author_id,
        )?;
        super::topic_engagement_guard::enforce_topic_engagement(
            &topic,
            super::topic_engagement_guard::TopicEngagementKind::UpdateTopic,
            &scope.security,
            Resource::ForumTopics,
        )?;
        super::edit_window::enforce_author_edit_window(
            &scope.security,
            Resource::ForumTopics,
            topic.author_id,
            topic.created_at,
            scope
                .settings
                .module_settings_in_tx(txn, tenant_id)
                .await?
                .max_edit_window_minutes,
            Utc::now(),
        )?;
        if !super::topic_write_audience::topic_write_audience_allows_in_tx(
            &self.db,
            txn,
            scope.audience_facts.clone(),
            scope.taxonomy.clone(),
            super::storage_scope(tenant_id)?,
            target.id(),
            &scope.security,
            scope.context.clone(),
        )
        .await?
            || forum_topic_translation::Entity::find()
                .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                .filter(forum_topic_translation::Column::TopicId.eq(target.id()))
                .filter(forum_topic_translation::Column::Locale.eq(locale))
                .one(txn)
                .await?
                .is_none()
        {
            return Err(ForumError::TopicNotFound(target.id()));
        }
        Ok(())
    }

    #[instrument(skip(self, context, request), fields(target_id = %request.target.id()))]
    pub async fn replace_attachment_relations(
        &self,
        context: PortContext,
        request: ForumAttachmentRelationAdmissionRequest,
    ) -> ForumResult<ForumAttachmentRelationSet> {
        self.replace_attachment_relations_guarded(context, request, None)
            .await
    }

    async fn replace_attachment_relations_guarded(
        &self,
        context: PortContext,
        request: ForumAttachmentRelationAdmissionRequest,
        cover_scope: Option<&ForumTopicCoverScope>,
    ) -> ForumResult<ForumAttachmentRelationSet> {
        let tenant_id = parse_context_tenant(&context)?;
        if tenant_id != request.tenant_id {
            return Err(ForumError::Validation(
                "Forum attachment relation tenant does not match the trusted port context"
                    .to_string(),
            ));
        }

        let batch = self
            .preparer
            .prepare(request)
            .map_err(attachment_admission_to_forum_error)?;
        let desired = batch.attachments();
        let target = batch.source().target();
        let locale = batch.source().locale().to_string();

        ensure_forum_target_exists(&self.db, tenant_id, target).await?;
        self.ensure_source_revision_current(tenant_id, target, batch.source().source_revision())
            .await?;

        let observed = self.load_head(&self.db, tenant_id, target, &locale).await?;
        if let Some(head) = observed {
            let current = self.load_relation_set_from_head(&self.db, head).await?;
            if cover_scope.is_none()
                && batch.expected_relation_revision() != current.relation_revision
                && same_requested_state(&batch, &current)
            {
                self.ensure_media_holds(&context, &current.attachments)
                    .await?;
                return Ok(current);
            }
            batch
                .expected_relation_revision()
                .check_expected(Some(current.relation_revision))
                .map_err(map_relation_revision_error)?;
        } else {
            batch
                .expected_relation_revision()
                .check_expected(None)
                .map_err(map_relation_revision_error)?;
        }

        if let Some(cover) = desired
            .iter()
            .find(|relation| relation.usage == ForumAttachmentUsage::TopicCover)
        {
            let media = self.cover_images.as_ref().ok_or_else(|| {
                ForumError::Validation("Forum topic cover image owner is unavailable".to_string())
            })?;
            let asset = media
                .get_asset(context.clone(), cover.media_id)
                .await
                .map_err(media_port_error)?;
            if asset.id != cover.media_id
                || asset.tenant_id != tenant_id
                || !asset.mime_type.starts_with("image/")
            {
                return Err(ForumError::Validation(
                    "Forum topic cover requires a tenant-owned image".to_string(),
                ));
            }
        }

        let new_references = desired
            .iter()
            .map(|relation| {
                (
                    relation.media_id,
                    if relation.usage == ForumAttachmentUsage::TopicCover {
                        // A new generation never reuses a retired cover reference.
                        // A delayed release cannot remove a later re-selection.
                        Uuid::new_v4()
                    } else {
                        forum_attachment_reference_id(
                            tenant_id,
                            target,
                            &locale,
                            relation.position,
                            relation.media_id,
                        )
                    },
                )
            })
            .collect::<Vec<_>>();

        for (relation, (media_id, reference_id)) in desired.iter().zip(&new_references) {
            if cover_scope.is_some() && relation.usage != ForumAttachmentUsage::TopicCover {
                // The cover-specific command preserves all existing ordinary
                // references verbatim; only the newly selected cover needs a hold.
                continue;
            }
            self.retain_media_reference(&context, *media_id, *reference_id)
                .await?;
        }

        let txn = if cover_scope.is_some() {
            super::engagement_mode::begin_settings_write(&self.db).await?
        } else {
            self.db.begin().await?
        };
        if cover_scope.is_some() {
            super::category_audience::lock_category_tree_in_tx(&txn, tenant_id).await?;
        }
        lock_forum_target(&txn, tenant_id, target).await?;
        if let Some(scope) = cover_scope {
            self.admit_cover_author_in_tx(&txn, scope, tenant_id, target, &locale)
                .await?;
        }

        self.ensure_source_revision_current_in(
            &txn,
            tenant_id,
            target,
            batch.source().source_revision(),
        )
        .await?;

        let (head, created_head, current) =
            match self.load_head(&txn, tenant_id, target, &locale).await? {
                Some(head) => {
                    let current = self.load_relation_set_from_head(&txn, head.clone()).await?;
                    (head, false, current)
                }
                None if batch.expected_relation_revision().is_empty() => {
                    insert_head(
                        &txn,
                        tenant_id,
                        target,
                        &locale,
                        ForumAttachmentRelationRevision::FIRST,
                        batch.source().source_revision(),
                    )
                    .await?;
                    let head = self
                        .load_head(&txn, tenant_id, target, &locale)
                        .await?
                        .ok_or(ForumError::AttachmentRelationInvariant)?;
                    (
                        head,
                        true,
                        empty_relation_set(tenant_id, target, locale.clone()),
                    )
                }
                None => {
                    txn.rollback().await?;
                    return Err(ForumError::RelationRevisionConflict);
                }
            };

        if !created_head && batch.expected_relation_revision() != current.relation_revision {
            if cover_scope.is_none() && same_requested_state(&batch, &current) {
                txn.rollback().await?;
                self.ensure_media_holds(&context, &current.attachments)
                    .await?;
                return Ok(current);
            }
            txn.rollback().await?;
            return Err(ForumError::RelationRevisionConflict);
        }

        let next_revision = if created_head {
            ForumAttachmentRelationRevision::FIRST
        } else {
            current
                .relation_revision
                .next()
                .map_err(|_| ForumError::AttachmentRelationRevisionExhausted)?
        };

        let old_references = current
            .attachments
            .iter()
            .map(|relation| (relation.reference_id, relation.media_id))
            .collect::<Vec<_>>();

        if !created_head {
            update_head(&txn, &head, next_revision, batch.source().source_revision()).await?;
        }
        delete_relations_for_head(&txn, &head).await?;
        insert_relations_for_head(&txn, tenant_id, target, &locale, desired, &new_references)
            .await?;

        let committed_set = ForumAttachmentRelationSet {
            tenant_id,
            target,
            locale: locale.clone(),
            relation_revision: next_revision,
            source_revision: Some(batch.source().source_revision()),
            attachments: desired
                .iter()
                .zip(new_references.iter())
                .map(
                    |(relation, (_, reference_id))| ForumAttachmentRelationRecord {
                        reference_id: *reference_id,
                        media_id: relation.media_id,
                        usage: relation.usage,
                        position: relation.position,
                        caption: relation.caption.clone(),
                    },
                )
                .collect(),
        };

        if let Err(db_error) = txn.commit().await {
            error!(
                error = %db_error,
                tenant_id = %tenant_id,
                target_id = %target.id(),
                "Forum attachment relation commit returned an ambiguous outcome; retained Media holds are intentionally preserved"
            );
            return Err(ForumError::Database(db_error));
        }

        let desired_refs = committed_set
            .attachments
            .iter()
            .map(|relation| relation.reference_id)
            .collect::<BTreeSet<_>>();

        for (reference_id, media_id) in old_references {
            if desired_refs.contains(&reference_id) {
                continue;
            }
            if let Err(error) = self
                .release_media_reference(&context, media_id, reference_id)
                .await
            {
                error!(
                    error = %error,
                    reference_id = %reference_id,
                    media_id = %media_id,
                    "Forum attachment relation committed but removed Media reference could not be released; conservative hold remains"
                );
            }
        }

        Ok(committed_set)
    }

    async fn retain_media_reference(
        &self,
        context: &PortContext,
        media_id: Uuid,
        reference_id: Uuid,
    ) -> ForumResult<()> {
        let media_context = context.clone().with_idempotency_key(format!(
            "{FORUM_ATTACHMENT_REFERENCE_PREFIX}:retain:{reference_id}"
        ));
        self.media
            .retain_asset_reference(
                media_context,
                media_id,
                MediaAssetReferenceInput {
                    owner_module: FORUM_MEDIA_OWNER_MODULE.to_string(),
                    reference_id,
                },
            )
            .await
            .map(|_| ())
            .map_err(media_port_error)
    }

    async fn release_media_reference(
        &self,
        context: &PortContext,
        media_id: Uuid,
        reference_id: Uuid,
    ) -> ForumResult<()> {
        let media_context = context.clone().with_idempotency_key(format!(
            "{FORUM_ATTACHMENT_REFERENCE_PREFIX}:release:{reference_id}"
        ));
        self.media
            .release_asset_reference(
                media_context,
                media_id,
                MediaAssetReferenceInput {
                    owner_module: FORUM_MEDIA_OWNER_MODULE.to_string(),
                    reference_id,
                },
            )
            .await
            .map_err(media_port_error)
    }

    async fn ensure_source_revision_current(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        expected: u64,
    ) -> ForumResult<()> {
        let current = match target.kind() {
            ForumContentTargetKind::Topic => {
                crate::services::revision::RevisionService::new(self.db.clone())
                    .current_topic_revision(super::storage_scope(tenant_id)?, target.id())
                    .await?
            }
            ForumContentTargetKind::Reply => {
                crate::services::revision::RevisionService::new(self.db.clone())
                    .current_reply_revision(super::storage_scope(tenant_id)?, target.id())
                    .await?
            }
        };

        if current == expected {
            Ok(())
        } else {
            Err(ForumError::AttachmentSourceRevisionConflict { expected, current })
        }
    }

    async fn ensure_source_revision_current_in<C: ConnectionTrait>(
        &self,
        connection: &C,
        tenant_id: Uuid,
        target: ForumContentTarget,
        expected: u64,
    ) -> ForumResult<()> {
        let current = match target.kind() {
            ForumContentTargetKind::Topic => {
                crate::services::revision::RevisionService::current_topic_revision_in(
                    connection,
                    super::storage_scope(tenant_id)?,
                    target.id(),
                )
                .await?
            }
            ForumContentTargetKind::Reply => {
                crate::services::revision::RevisionService::current_reply_revision_in(
                    connection,
                    super::storage_scope(tenant_id)?,
                    target.id(),
                )
                .await?
            }
        };

        if current == expected {
            Ok(())
        } else {
            Err(ForumError::AttachmentSourceRevisionConflict { expected, current })
        }
    }

    async fn ensure_media_holds(
        &self,
        context: &PortContext,
        attachments: &[ForumAttachmentRelationRecord],
    ) -> ForumResult<()> {
        for relation in attachments {
            self.retain_media_reference(context, relation.media_id, relation.reference_id)
                .await?;
        }
        Ok(())
    }

    async fn load_head<C: ConnectionTrait>(
        &self,
        connection: &C,
        tenant_id: Uuid,
        target: ForumContentTarget,
        locale: &str,
    ) -> ForumResult<Option<forum_attachment_relation_head::Model>> {
        Ok(forum_attachment_relation_head::Entity::find()
            .filter(forum_attachment_relation_head::Column::TenantId.eq(tenant_id))
            .filter(
                forum_attachment_relation_head::Column::TargetKind
                    .eq(target_kind_value(target.kind())),
            )
            .filter(forum_attachment_relation_head::Column::TargetId.eq(target.id()))
            .filter(forum_attachment_relation_head::Column::Locale.eq(locale))
            .one(connection)
            .await?)
    }

    async fn load_relation_set_from_head<C: ConnectionTrait>(
        &self,
        connection: &C,
        head: forum_attachment_relation_head::Model,
    ) -> ForumResult<ForumAttachmentRelationSet> {
        let relation_revision = ForumAttachmentRelationRevision::new(head.relation_revision)
            .map_err(|_| ForumError::AttachmentRelationInvariant)?;
        let source_revision = u64::try_from(head.source_revision)
            .ok()
            .filter(|value| *value > 0)
            .ok_or(ForumError::AttachmentRelationInvariant)?;
        let target = match parse_target_kind(&head.target_kind)? {
            ForumContentTargetKind::Topic => ForumContentTarget::topic(head.target_id),
            ForumContentTargetKind::Reply => ForumContentTarget::reply(head.target_id),
        };

        let rows = forum_attachment_relation::Entity::find()
            .filter(forum_attachment_relation::Column::TenantId.eq(head.tenant_id))
            .filter(forum_attachment_relation::Column::TargetKind.eq(&head.target_kind))
            .filter(forum_attachment_relation::Column::TargetId.eq(head.target_id))
            .filter(forum_attachment_relation::Column::Locale.eq(&head.locale))
            .order_by_asc(forum_attachment_relation::Column::Position)
            .all(connection)
            .await?;

        if rows.len() > crate::attachment_relation::MAX_FORUM_ATTACHMENTS_PER_SET {
            return Err(ForumError::AttachmentRelationInvariant);
        }

        let mut attachments = Vec::with_capacity(rows.len());
        let mut has_cover = false;
        for row in rows {
            let position = u16::try_from(row.position)
                .ok()
                .filter(|value| {
                    usize::from(*value) < crate::attachment_relation::MAX_FORUM_ATTACHMENTS_PER_SET
                })
                .ok_or(ForumError::AttachmentRelationInvariant)?;
            if row.media_id.is_nil() || row.reference_id.is_nil() {
                return Err(ForumError::AttachmentRelationInvariant);
            }
            let expected_reference_id = forum_attachment_reference_id(
                head.tenant_id,
                target,
                &head.locale,
                position,
                row.media_id,
            );
            if !row.is_topic_cover && row.reference_id != expected_reference_id {
                return Err(ForumError::AttachmentRelationInvariant);
            }
            let usage = match (row.usage.as_str(), row.is_topic_cover) {
                ("inline", false) => ForumAttachmentUsage::Inline,
                ("attachment", false) => ForumAttachmentUsage::Attachment,
                ("attachment", true)
                    if target.kind() == ForumContentTargetKind::Topic && !has_cover =>
                {
                    has_cover = true;
                    ForumAttachmentUsage::TopicCover
                }
                _ => return Err(ForumError::AttachmentRelationInvariant),
            };
            if row.caption.as_deref().is_some_and(|caption| {
                caption.len() > crate::attachment_relation::MAX_FORUM_ATTACHMENT_CAPTION_BYTES
                    || caption.chars().any(char::is_control)
            }) {
                return Err(ForumError::AttachmentRelationInvariant);
            }
            attachments.push(ForumAttachmentRelationRecord {
                reference_id: row.reference_id,
                media_id: row.media_id,
                usage,
                position,
                caption: row.caption,
            });
        }

        if has_cover
            && attachments.last().map(|relation| relation.usage)
                != Some(ForumAttachmentUsage::TopicCover)
        {
            return Err(ForumError::AttachmentRelationInvariant);
        }
        for (expected, row) in attachments.iter().enumerate() {
            if usize::from(row.position) != expected {
                return Err(ForumError::AttachmentRelationInvariant);
            }
        }

        Ok(ForumAttachmentRelationSet {
            tenant_id: head.tenant_id,
            target,
            locale: head.locale,
            relation_revision,
            source_revision: Some(source_revision),
            attachments,
        })
    }
}

fn cover_snapshot(
    set: &ForumAttachmentRelationSet,
    source_revision: u64,
) -> ForumTopicCoverSnapshot {
    ForumTopicCoverSnapshot {
        media_id: set
            .attachments
            .iter()
            .find(|relation| relation.usage == ForumAttachmentUsage::TopicCover)
            .map(|relation| relation.media_id),
        source_revision,
        relation_revision: set.relation_revision,
    }
}

async fn ensure_forum_target_exists<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    target: ForumContentTarget,
) -> ForumResult<()> {
    let exists = match target.kind() {
        ForumContentTargetKind::Topic => forum_topic::Entity::find()
            .select_only()
            .column(forum_topic::Column::Id)
            .filter(forum_topic::Column::TenantId.eq(tenant_id))
            .filter(forum_topic::Column::Id.eq(target.id()))
            .into_tuple::<Uuid>()
            .one(connection)
            .await?
            .is_some(),
        ForumContentTargetKind::Reply => forum_reply::Entity::find()
            .select_only()
            .column(forum_reply::Column::Id)
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::Id.eq(target.id()))
            .into_tuple::<Uuid>()
            .one(connection)
            .await?
            .is_some(),
    };

    if exists {
        Ok(())
    } else {
        Err(match target.kind() {
            ForumContentTargetKind::Topic => ForumError::TopicNotFound(target.id()),
            ForumContentTargetKind::Reply => ForumError::ReplyNotFound(target.id()),
        })
    }
}

async fn lock_forum_target<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    target: ForumContentTarget,
) -> ForumResult<()> {
    let rows = match target.kind() {
        ForumContentTargetKind::Topic => {
            forum_topic::Entity::update_many()
                .col_expr(
                    forum_topic::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::col(forum_topic::Column::UpdatedAt),
                )
                .filter(forum_topic::Column::TenantId.eq(tenant_id))
                .filter(forum_topic::Column::Id.eq(target.id()))
                .exec(connection)
                .await?
                .rows_affected
        }
        ForumContentTargetKind::Reply => {
            forum_reply::Entity::update_many()
                .col_expr(
                    forum_reply::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::col(forum_reply::Column::UpdatedAt),
                )
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .filter(forum_reply::Column::Id.eq(target.id()))
                .exec(connection)
                .await?
                .rows_affected
        }
    };

    if rows != 1 {
        return Err(match target.kind() {
            ForumContentTargetKind::Topic => ForumError::TopicNotFound(target.id()),
            ForumContentTargetKind::Reply => ForumError::ReplyNotFound(target.id()),
        });
    }
    Ok(())
}

async fn insert_head<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
    relation_revision: ForumAttachmentRelationRevision,
    source_revision: u64,
) -> ForumResult<()> {
    let model = forum_attachment_relation_head::ActiveModel {
        tenant_id: Set(tenant_id),
        target_kind: Set(target_kind_value(target.kind()).to_string()),
        target_id: Set(target.id()),
        locale: Set(locale.to_string()),
        relation_revision: Set(relation_revision.value()),
        source_revision: Set(
            i64::try_from(source_revision).map_err(|_| ForumError::AttachmentRelationInvariant)?
        ),
        updated_at: Set(Utc::now().fixed_offset()),
    };
    model.insert(connection).await?;
    Ok(())
}

async fn update_head<C: ConnectionTrait>(
    connection: &C,
    head: &forum_attachment_relation_head::Model,
    relation_revision: ForumAttachmentRelationRevision,
    source_revision: u64,
) -> ForumResult<()> {
    let mut model: forum_attachment_relation_head::ActiveModel = head.clone().into();
    model.relation_revision = Set(relation_revision.value());
    model.source_revision =
        Set(i64::try_from(source_revision).map_err(|_| ForumError::AttachmentRelationInvariant)?);
    model.updated_at = Set(Utc::now().fixed_offset());
    model.update(connection).await?;
    Ok(())
}

async fn delete_relations_for_head<C: ConnectionTrait>(
    connection: &C,
    head: &forum_attachment_relation_head::Model,
) -> ForumResult<()> {
    forum_attachment_relation::Entity::delete_many()
        .filter(forum_attachment_relation::Column::TenantId.eq(head.tenant_id))
        .filter(forum_attachment_relation::Column::TargetKind.eq(&head.target_kind))
        .filter(forum_attachment_relation::Column::TargetId.eq(head.target_id))
        .filter(forum_attachment_relation::Column::Locale.eq(&head.locale))
        .exec(connection)
        .await?;
    Ok(())
}

async fn insert_relations_for_head<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
    attachments: &[crate::attachment_relation::ForumPreparedAttachmentRelation],
    references: &[(Uuid, Uuid)],
) -> ForumResult<()> {
    if attachments.is_empty() {
        return Ok(());
    }

    let rows = attachments
        .iter()
        .zip(references.iter())
        .map(
            |(relation, (_, reference_id))| forum_attachment_relation::ActiveModel {
                reference_id: Set(*reference_id),
                tenant_id: Set(tenant_id),
                target_kind: Set(target_kind_value(target.kind()).to_string()),
                target_id: Set(target.id()),
                locale: Set(locale.to_string()),
                position: Set(i32::from(relation.position)),
                media_id: Set(relation.media_id),
                usage: Set(usage_value(relation.usage).to_string()),
                is_topic_cover: Set(relation.usage == ForumAttachmentUsage::TopicCover),
                caption: Set(relation.caption.clone()),
                created_at: sea_orm::ActiveValue::NotSet,
            },
        )
        .collect::<Vec<_>>();

    forum_attachment_relation::Entity::insert_many(rows)
        .exec(connection)
        .await?;
    Ok(())
}

fn same_requested_state(
    batch: &crate::attachment_relation::ForumPreparedAttachmentRelationBatch,
    current: &ForumAttachmentRelationSet,
) -> bool {
    if batch.source().source_revision() != current.source_revision.unwrap_or_default()
        || batch.attachments().len() != current.attachments.len()
    {
        return false;
    }

    batch
        .attachments()
        .iter()
        .zip(current.attachments.iter())
        .all(|(requested, current)| {
            requested.media_id == current.media_id
                && requested.usage == current.usage
                && requested.position == current.position
                && requested.caption == current.caption
        })
}

fn empty_relation_set(
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: String,
) -> ForumAttachmentRelationSet {
    ForumAttachmentRelationSet {
        tenant_id,
        target,
        locale,
        relation_revision: ForumAttachmentRelationRevision::EMPTY,
        source_revision: None,
        attachments: Vec::new(),
    }
}

fn parse_context_tenant(context: &PortContext) -> ForumResult<Uuid> {
    Uuid::parse_str(&context.tenant_id).map_err(|_| {
        ForumError::Validation(
            "Forum attachment relation context must carry a UUID tenant ID".to_string(),
        )
    })
}

fn validate_context_target(tenant_id: Uuid, target: ForumContentTarget) -> ForumResult<()> {
    if tenant_id.is_nil() || target.id().is_nil() {
        return Err(ForumError::Validation(
            "Forum attachment relation requires non-nil tenant and target IDs".to_string(),
        ));
    }
    Ok(())
}

fn normalize_locale(locale: &str) -> ForumResult<String> {
    rustok_api::normalize_locale_tag(locale)
        .ok_or_else(|| ForumError::Validation("Invalid locale".to_string()))
}

fn target_kind_value(kind: ForumContentTargetKind) -> &'static str {
    match kind {
        ForumContentTargetKind::Topic => "topic",
        ForumContentTargetKind::Reply => "reply",
    }
}

fn parse_target_kind(value: &str) -> ForumResult<ForumContentTargetKind> {
    match value {
        "topic" => Ok(ForumContentTargetKind::Topic),
        "reply" => Ok(ForumContentTargetKind::Reply),
        _ => Err(ForumError::AttachmentRelationInvariant),
    }
}

fn usage_value(usage: ForumAttachmentUsage) -> &'static str {
    match usage {
        ForumAttachmentUsage::Inline => "inline",
        ForumAttachmentUsage::Attachment | ForumAttachmentUsage::TopicCover => "attachment",
    }
}

fn forum_attachment_reference_id(
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
    position: u16,
    media_id: Uuid,
) -> Uuid {
    // Stable CAS identity: SHA-256(identity) → first 16 bytes → UUID v4.
    // We intentionally do NOT use Uuid::new_v5 (SHA-1, 3.x naming) so the 48-bit
    // prefix collision space and byte layout stay compatible with data already
    // stored. `locale` is already normalized via `normalize_locale`, so
    // `en-US` vs `en-us` cannot fork the identity.
    let identity = format!(
        "{FORUM_ATTACHMENT_REFERENCE_PREFIX}:{tenant_id}:{}:{}:{locale}:{position}:{media_id}",
        target_kind_value(target.kind()),
        target.id(),
    );
    let digest = Sha256::digest(identity.as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn attachment_admission_to_forum_error(error: ForumAttachmentRelationAdmissionError) -> ForumError {
    ForumError::Validation(error.to_string())
}

fn map_relation_revision_error(
    error: crate::attachment_relation::ForumAttachmentRelationRevisionError,
) -> ForumError {
    match error {
        crate::attachment_relation::ForumAttachmentRelationRevisionError::Negative { .. } => {
            ForumError::AttachmentRelationInvariant
        }
        crate::attachment_relation::ForumAttachmentRelationRevisionError::Exhausted => {
            ForumError::AttachmentRelationRevisionExhausted
        }
        crate::attachment_relation::ForumAttachmentRelationRevisionError::Conflict { .. } => {
            ForumError::RelationRevisionConflict
        }
    }
}

fn media_port_error(error: PortError) -> ForumError {
    ForumError::capability_failure(
        "forum.media.asset_reference_retention",
        error.code,
        error.message,
        error.retryable,
    )
}

#[cfg(test)]
mod tests {
    use super::forum_attachment_reference_id;
    use crate::attachment_relation::ForumContentTarget;
    use uuid::Uuid;

    #[test]
    fn attachment_reference_identity_is_stable_and_changes_with_position_or_media() {
        let tenant = Uuid::new_v4();
        let target = ForumContentTarget::topic(Uuid::new_v4());
        let media_a = Uuid::new_v4();
        let media_b = Uuid::new_v4();

        let original = forum_attachment_reference_id(tenant, target, "en", 0, media_a);
        assert_eq!(
            original,
            forum_attachment_reference_id(tenant, target, "en", 0, media_a)
        );
        assert_ne!(
            original,
            forum_attachment_reference_id(tenant, target, "en", 0, media_b)
        );
        assert_ne!(
            original,
            forum_attachment_reference_id(tenant, target, "en", 1, media_a)
        );
    }
}
