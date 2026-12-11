use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use chrono::Utc;
use rustok_api::{Action, PortContext, Resource, TenantLocale};
use rustok_core::{PermissionScope, SecurityContext, generate_id};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OpaqueCursor, OwnerSlug, ResourceKind,
    TranslationResourceLifecycle, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangesRequest, TranslationTargetRegistry,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
    QuerySelect, Set, TransactionTrait, sea_query::OnConflict,
};
use uuid::Uuid;

use crate::{
    TranslationError, TranslationResult,
    entities::{inventory_resource, provider_checkpoint},
    memory::record_owner_deletion,
    observability::{self, ProviderOperation},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationInventorySyncResult {
    pub observed_resources: u64,
    pub checkpoint: Option<OpaqueCursor>,
    pub checkpoint_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationInventoryRebuildResult {
    pub observed_resources: u64,
    pub checkpoint: Option<OpaqueCursor>,
    pub checkpoint_revision: i64,
}

const MAX_FULL_RESCAN_CHANGE_PAGES: usize = 10_000;
const MAX_FULL_RESCAN_RESOURCES: usize = 100_000;
const MAX_FULL_RESCAN_LIST_PAGES: usize = 100_000;

pub struct TranslationInventoryService {
    database: DatabaseConnection,
    providers: Arc<TranslationTargetRegistry>,
}

impl TranslationInventoryService {
    pub fn new(database: DatabaseConnection, providers: Arc<TranslationTargetRegistry>) -> Self {
        Self {
            database,
            providers,
        }
    }

    pub async fn sync_provider_changes(
        &self,
        context: PortContext,
        owner_slug: OwnerSlug,
        resource_kind: ResourceKind,
        limit: u16,
    ) -> TranslationResult<TranslationInventorySyncResult> {
        observability::observe_provider_operation(
            ProviderOperation::ChangeSync,
            self.sync_provider_changes_inner(context, owner_slug, resource_kind, limit),
        )
        .await
        .map(|(result, _)| result)
    }

    async fn sync_provider_changes_inner(
        &self,
        context: PortContext,
        owner_slug: OwnerSlug,
        resource_kind: ResourceKind,
        limit: u16,
    ) -> TranslationResult<(TranslationInventorySyncResult, bool)> {
        context.require_policy(rustok_api::PortCallPolicy::read())?;
        let security = SecurityContext::try_from_port_context(&context)?;
        if security.get_scope(Resource::Translations, Action::Update) == PermissionScope::None {
            return Err(TranslationError::Forbidden);
        }
        let tenant_id =
            Uuid::parse_str(&context.tenant_id).map_err(|_| TranslationError::InvalidTenantId)?;
        let provider = self
            .providers
            .get(&owner_slug, &resource_kind)
            .ok_or_else(|| TranslationError::ProviderNotFound {
                owner_slug: owner_slug.as_str().to_string(),
                resource_kind: resource_kind.as_str().to_string(),
            })?;
        if !provider
            .descriptor()
            .capabilities
            .contains(&TranslationTargetCapability::ChangeCursor)
        {
            return Err(TranslationError::ChangeCursorUnavailable);
        }
        let checkpoint = provider_checkpoint::Entity::find()
            .filter(provider_checkpoint::Column::TenantId.eq(tenant_id))
            .filter(provider_checkpoint::Column::OwnerSlug.eq(owner_slug.as_str()))
            .filter(provider_checkpoint::Column::ResourceKind.eq(resource_kind.as_str()))
            .one(&self.database)
            .await?;
        let after = checkpoint
            .as_ref()
            .and_then(|row| row.cursor.as_deref())
            .map(OpaqueCursor::new)
            .transpose()
            .map_err(|_| TranslationError::CheckpointConflict)?;
        let request = TranslationTargetChangesRequest {
            after: after.clone(),
            limit,
        };
        request
            .validate()
            .map_err(|error| TranslationError::InvalidRequest(error.to_string()))?;
        let page = provider.read_changes(context, request).await?;
        if page.changes.len() > usize::from(limit) {
            return Err(TranslationError::InvalidRequest(
                "translation provider change page exceeded its requested bound".to_string(),
            ));
        }
        if !page.changes.is_empty() && page.next_cursor.is_none() {
            return Err(TranslationError::MissingCheckpointCursor);
        }
        if !page.changes.is_empty()
            && page.next_cursor.as_ref().map(OpaqueCursor::as_str)
                == after.as_ref().map(OpaqueCursor::as_str)
        {
            return Err(TranslationError::CursorDidNotAdvance);
        }
        let mut latest_changes = BTreeMap::new();
        // Inventory is a last-observation projection, but deletion is durable
        // lifecycle evidence for already ingested memory. Coalescing it away
        // would permanently lose the retention trigger when the cursor commits.
        let mut deletion_evidence = BTreeMap::new();
        for change in page.changes {
            if change.identity.owner_slug != owner_slug
                || change.identity.resource_kind != resource_kind
            {
                return Err(TranslationError::ProviderIdentityMismatch);
            }
            let key = (
                change.identity.resource_id.as_str().to_string(),
                change
                    .identity
                    .subresource_id
                    .as_ref()
                    .map(|value| value.as_str().to_string())
                    .unwrap_or_default(),
            );
            if change.lifecycle == TranslationResourceLifecycle::Deleted {
                deletion_evidence
                    .entry(key.clone())
                    .or_insert_with(|| change.clone());
            }
            latest_changes.insert(key, change);
        }
        // A sparse page may advance an opaque cursor without returning rows.
        // Only a page with no changes and no cursor advancement ends the drain.
        let drained = latest_changes.is_empty()
            && page
                .next_cursor
                .as_ref()
                .is_none_or(|next| Some(next) == after.as_ref());
        let now = Utc::now().fixed_offset();
        let transaction = self.database.begin().await?;
        if matches!(self.database.get_database_backend(), DbBackend::Sqlite) {
            use sea_orm::ConnectionTrait;
            if let Err(error) = transaction
                .execute_unprepared("PRAGMA busy_timeout = 5000")
                .await
            {
                tracing::debug!(error = %error, "translation inventory busy_timeout PRAGMA best-effort failed");
            }
        }
        // Insert (or conflict) inside the same transaction. On SQLite this is
        // also the first write, acquiring the writer lock before any reads.
        provider_checkpoint::Entity::insert(provider_checkpoint::ActiveModel {
            id: Set(generate_id()),
            tenant_id: Set(tenant_id),
            owner_slug: Set(owner_slug.as_str().to_string()),
            resource_kind: Set(resource_kind.as_str().to_string()),
            cursor: Set(None),
            revision: Set(0),
            updated_at: Set(now),
        })
        .on_conflict(
            OnConflict::columns([
                provider_checkpoint::Column::TenantId,
                provider_checkpoint::Column::OwnerSlug,
                provider_checkpoint::Column::ResourceKind,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(&transaction)
        .await?;
        let current_checkpoint_query = provider_checkpoint::Entity::find()
            .filter(provider_checkpoint::Column::TenantId.eq(tenant_id))
            .filter(provider_checkpoint::Column::OwnerSlug.eq(owner_slug.as_str()))
            .filter(provider_checkpoint::Column::ResourceKind.eq(resource_kind.as_str()));
        // PostgreSQL/MySQL lock the checkpoint row; SQLite already holds the
        // database writer lock acquired by the first write in this transaction.
        let current_checkpoint = match self.database.get_database_backend() {
            DbBackend::Postgres | DbBackend::MySql => {
                current_checkpoint_query
                    .lock_exclusive()
                    .one(&transaction)
                    .await?
            }
            DbBackend::Sqlite => current_checkpoint_query.one(&transaction).await?,
            _ => {
                return Err(TranslationError::Database(sea_orm::DbErr::Custom(
                    "unsupported SeaORM database backend for inventory checkpoint query"
                        .to_string(),
                )));
            }
        }
        .ok_or(TranslationError::CheckpointConflict)?;
        let expected_revision = checkpoint.as_ref().map_or(0, |row| row.revision);
        let expected_cursor = checkpoint.as_ref().and_then(|row| row.cursor.as_deref());
        if current_checkpoint.revision != expected_revision
            || current_checkpoint.cursor.as_deref() != expected_cursor
        {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback inventory sync checkpoint conflict transaction");
            }
            return Err(TranslationError::CheckpointConflict);
        }

        let resource_ids = latest_changes
            .keys()
            .map(|(resource_id, _)| resource_id.clone())
            .collect::<Vec<_>>();
        let existing_rows = if resource_ids.is_empty() {
            Vec::new()
        } else {
            inventory_resource::Entity::find()
                .filter(inventory_resource::Column::TenantId.eq(tenant_id))
                .filter(inventory_resource::Column::OwnerSlug.eq(owner_slug.as_str()))
                .filter(inventory_resource::Column::ResourceKind.eq(resource_kind.as_str()))
                .filter(inventory_resource::Column::ResourceId.is_in(resource_ids))
                .all(&transaction)
                .await?
        };
        let mut existing_by_identity = existing_rows
            .into_iter()
            .map(|row| ((row.resource_id.clone(), row.subresource_key.clone()), row))
            .collect::<BTreeMap<_, _>>();

        for (identity_key, change) in &latest_changes {
            let identity = &change.identity;
            let lifecycle = lifecycle_name(change.lifecycle).to_string();
            if let Some(existing) = existing_by_identity.remove(identity_key) {
                let mut active: inventory_resource::ActiveModel = existing.into();
                active.resource_revision = Set(change.resource_revision.as_str().to_string());
                active.lifecycle = Set(lifecycle);
                active.observed_at = Set(now);
                active.update(&transaction).await?;
            } else {
                inventory_resource::ActiveModel {
                    id: Set(generate_id()),
                    tenant_id: Set(tenant_id),
                    owner_slug: Set(identity.owner_slug.as_str().to_string()),
                    resource_kind: Set(identity.resource_kind.as_str().to_string()),
                    resource_id: Set(identity.resource_id.as_str().to_string()),
                    subresource_key: Set(identity_key.1.clone()),
                    resource_revision: Set(change.resource_revision.as_str().to_string()),
                    lifecycle: Set(lifecycle),
                    observed_at: Set(now),
                }
                .insert(&transaction)
                .await?;
            }
        }
        // Keep the first explicit deletion per identity, independent of the
        // last lifecycle observation. Stable identity order matches inventory
        // writes. Repeated deletion delivery is idempotent in the memory layer.
        for deletion in deletion_evidence.values() {
            record_owner_deletion(
                &transaction,
                tenant_id,
                &deletion.identity,
                deletion.resource_revision.as_str(),
                now,
            )
            .await?;
        }

        let cursor = page.next_cursor.clone().or_else(|| {
            current_checkpoint
                .cursor
                .as_deref()
                .and_then(|value| OpaqueCursor::new(value).ok())
        });
        let checkpoint_revision = current_checkpoint
            .revision
            .checked_add(1)
            .ok_or(TranslationError::CheckpointConflict)?;
        let update = provider_checkpoint::Entity::update_many()
            .col_expr(
                provider_checkpoint::Column::Cursor,
                sea_orm::sea_query::Expr::value(
                    cursor.as_ref().map(|value| value.as_str().to_string()),
                ),
            )
            .col_expr(
                provider_checkpoint::Column::Revision,
                sea_orm::sea_query::Expr::value(checkpoint_revision),
            )
            .col_expr(
                provider_checkpoint::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(provider_checkpoint::Column::Id.eq(current_checkpoint.id))
            .filter(provider_checkpoint::Column::Revision.eq(current_checkpoint.revision))
            .exec(&transaction)
            .await?;
        if update.rows_affected != 1 {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback inventory checkpoint update transaction");
            }
            return Err(TranslationError::CheckpointConflict);
        }
        transaction.commit().await?;

        Ok((
            TranslationInventorySyncResult {
                observed_resources: latest_changes.len() as u64,
                checkpoint: cursor,
                checkpoint_revision,
            },
            drained,
        ))
    }

    pub async fn rebuild_provider_inventory(
        &self,
        context: PortContext,
        owner_slug: OwnerSlug,
        resource_kind: ResourceKind,
        source_locale: TenantLocale,
        target_locale: TenantLocale,
        page_size: u16,
    ) -> TranslationResult<TranslationInventoryRebuildResult> {
        observability::observe_provider_operation(
            ProviderOperation::InventoryRebuild,
            self.rebuild_provider_inventory_inner(
                context,
                owner_slug,
                resource_kind,
                source_locale,
                target_locale,
                page_size,
            ),
        )
        .await
    }

    async fn rebuild_provider_inventory_inner(
        &self,
        context: PortContext,
        owner_slug: OwnerSlug,
        resource_kind: ResourceKind,
        source_locale: TenantLocale,
        target_locale: TenantLocale,
        page_size: u16,
    ) -> TranslationResult<TranslationInventoryRebuildResult> {
        let list_request = ListTranslationResourcesRequest {
            source_locale: source_locale.clone(),
            target_locale: target_locale.clone(),
            cursor: None,
            limit: page_size,
        };
        list_request
            .validate()
            .map_err(|error| TranslationError::InvalidRequest(error.to_string()))?;
        let provider = self
            .providers
            .get(&owner_slug, &resource_kind)
            .ok_or_else(|| TranslationError::ProviderNotFound {
                owner_slug: owner_slug.as_str().to_string(),
                resource_kind: resource_kind.as_str().to_string(),
            })?;
        if !provider
            .descriptor()
            .capabilities
            .contains(&TranslationTargetCapability::ListResources)
        {
            return Err(TranslationError::FullRescanUnavailable);
        }

        let mut drained_checkpoint = None;
        for _ in 0..MAX_FULL_RESCAN_CHANGE_PAGES {
            let (result, drained) = observability::observe_provider_operation(
                ProviderOperation::ChangeSync,
                self.sync_provider_changes_inner(
                    context.clone(),
                    owner_slug.clone(),
                    resource_kind.clone(),
                    page_size,
                ),
            )
            .await?;
            if drained {
                drained_checkpoint = Some(result);
                break;
            }
        }
        let expected_checkpoint =
            drained_checkpoint.ok_or(TranslationError::FullRescanChangeDrainLimit)?;

        let tenant_id =
            Uuid::parse_str(&context.tenant_id).map_err(|_| TranslationError::InvalidTenantId)?;

        let mut resources = BTreeMap::<(String, String), TranslationTargetChange>::new();
        let mut cursor = None;
        let mut seen_cursors = BTreeSet::new();
        let mut list_pages = 0usize;
        loop {
            list_pages += 1;
            if list_pages > MAX_FULL_RESCAN_LIST_PAGES {
                return Err(TranslationError::FullRescanResourceLimit);
            }
            let request = ListTranslationResourcesRequest {
                source_locale: source_locale.clone(),
                target_locale: target_locale.clone(),
                cursor: cursor.clone(),
                limit: page_size,
            };
            let page = provider
                .list_inventory_resources(context.clone(), request)
                .await?;
            if page.changes.len() > usize::from(page_size) {
                return Err(TranslationError::FullRescanPageOverflow);
            }
            if page
                .next_cursor
                .as_ref()
                .is_some_and(|next| !seen_cursors.insert(next.as_str().to_string()))
            {
                return Err(TranslationError::FullRescanCursorDidNotAdvance);
            }
            for resource in page.changes {
                if resource.identity.owner_slug != owner_slug
                    || resource.identity.resource_kind != resource_kind
                {
                    return Err(TranslationError::ProviderIdentityMismatch);
                }
                let key = (
                    resource.identity.resource_id.as_str().to_string(),
                    resource
                        .identity
                        .subresource_id
                        .as_ref()
                        .map(|value| value.as_str().to_string())
                        .unwrap_or_default(),
                );
                if let Some(previous) = resources.insert(key, resource.clone())
                    && previous != resource
                {
                    return Err(TranslationError::InvalidRequest(
                        "translation inventory baseline contains conflicting resource observations"
                            .to_string(),
                    ));
                }
                if resources.len() > MAX_FULL_RESCAN_RESOURCES {
                    return Err(TranslationError::FullRescanResourceLimit);
                }
            }
            match page.next_cursor {
                Some(next_cursor) => cursor = Some(next_cursor),
                None => break,
            }
        }

        let now = Utc::now().fixed_offset();
        let transaction = self.database.begin().await?;
        if matches!(self.database.get_database_backend(), DbBackend::Sqlite) {
            use sea_orm::ConnectionTrait;
            if let Err(error) = transaction
                .execute_unprepared("PRAGMA busy_timeout = 5000")
                .await
            {
                tracing::debug!(error = %error, "translation inventory busy_timeout PRAGMA best-effort failed");
            }
        }
        if self.database.get_database_backend() == DbBackend::Sqlite {
            // Acquire the writer lock before reading the checkpoint. A deferred
            // read transaction cannot safely upgrade after a concurrent writer.
            let lock = provider_checkpoint::Entity::update_many()
                .col_expr(
                    provider_checkpoint::Column::Revision,
                    sea_orm::sea_query::Expr::col(provider_checkpoint::Column::Revision),
                )
                .filter(provider_checkpoint::Column::TenantId.eq(tenant_id))
                .filter(provider_checkpoint::Column::OwnerSlug.eq(owner_slug.as_str()))
                .filter(provider_checkpoint::Column::ResourceKind.eq(resource_kind.as_str()))
                .filter(
                    provider_checkpoint::Column::Revision
                        .eq(expected_checkpoint.checkpoint_revision),
                )
                .exec(&transaction)
                .await?;
            if lock.rows_affected != 1 {
                return Err(TranslationError::CheckpointConflict);
            }
        }
        let current_checkpoint_query = provider_checkpoint::Entity::find()
            .filter(provider_checkpoint::Column::TenantId.eq(tenant_id))
            .filter(provider_checkpoint::Column::OwnerSlug.eq(owner_slug.as_str()))
            .filter(provider_checkpoint::Column::ResourceKind.eq(resource_kind.as_str()));
        // PostgreSQL/MySQL lock the checkpoint row; SQLite already holds the
        // database writer lock acquired by the first write in this transaction.
        let current_checkpoint = match self.database.get_database_backend() {
            DbBackend::Postgres | DbBackend::MySql => {
                current_checkpoint_query
                    .lock_exclusive()
                    .one(&transaction)
                    .await?
            }
            DbBackend::Sqlite => current_checkpoint_query.one(&transaction).await?,
            _ => {
                return Err(TranslationError::Database(sea_orm::DbErr::Custom(
                    "unsupported SeaORM database backend for inventory checkpoint query"
                        .to_string(),
                )));
            }
        }
        .ok_or(TranslationError::CheckpointConflict)?;
        if current_checkpoint.revision != expected_checkpoint.checkpoint_revision
            || current_checkpoint.cursor.as_deref()
                != expected_checkpoint
                    .checkpoint
                    .as_ref()
                    .map(OpaqueCursor::as_str)
        {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback inventory baseline checkpoint conflict transaction");
            }
            return Err(TranslationError::CheckpointConflict);
        }

        inventory_resource::Entity::delete_many()
            .filter(inventory_resource::Column::TenantId.eq(tenant_id))
            .filter(inventory_resource::Column::OwnerSlug.eq(owner_slug.as_str()))
            .filter(inventory_resource::Column::ResourceKind.eq(resource_kind.as_str()))
            .exec(&transaction)
            .await?;
        for ((_, subresource_key), resource) in &resources {
            inventory_resource::ActiveModel {
                id: Set(generate_id()),
                tenant_id: Set(tenant_id),
                owner_slug: Set(owner_slug.as_str().to_string()),
                resource_kind: Set(resource_kind.as_str().to_string()),
                resource_id: Set(resource.identity.resource_id.as_str().to_string()),
                subresource_key: Set(subresource_key.clone()),
                resource_revision: Set(resource.resource_revision.as_str().to_string()),
                lifecycle: Set(lifecycle_name(resource.lifecycle).to_string()),
                observed_at: Set(now),
            }
            .insert(&transaction)
            .await?;
            if resource.lifecycle == TranslationResourceLifecycle::Deleted {
                record_owner_deletion(
                    &transaction,
                    tenant_id,
                    &resource.identity,
                    resource.resource_revision.as_str(),
                    now,
                )
                .await?;
            }
        }

        let checkpoint_revision = current_checkpoint
            .revision
            .checked_add(1)
            .ok_or(TranslationError::CheckpointConflict)?;
        let update = provider_checkpoint::Entity::update_many()
            .col_expr(
                provider_checkpoint::Column::Revision,
                sea_orm::sea_query::Expr::value(checkpoint_revision),
            )
            .col_expr(
                provider_checkpoint::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(provider_checkpoint::Column::Id.eq(current_checkpoint.id))
            .filter(provider_checkpoint::Column::Revision.eq(current_checkpoint.revision))
            .exec(&transaction)
            .await?;
        if update.rows_affected != 1 {
            return Err(TranslationError::CheckpointConflict);
        }
        let checkpoint = current_checkpoint
            .cursor
            .as_deref()
            .map(OpaqueCursor::new)
            .transpose()
            .map_err(|_| TranslationError::CheckpointConflict)?;
        transaction.commit().await?;
        Ok(TranslationInventoryRebuildResult {
            observed_resources: resources.len() as u64,
            checkpoint,
            checkpoint_revision,
        })
    }
}

fn lifecycle_name(lifecycle: TranslationResourceLifecycle) -> &'static str {
    match lifecycle {
        TranslationResourceLifecycle::Active => "active",
        TranslationResourceLifecycle::Archived => "archived",
        TranslationResourceLifecycle::Deleted => "deleted",
        TranslationResourceLifecycle::Unavailable => "unavailable",
    }
}
