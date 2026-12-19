use async_trait::async_trait;
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource};
use rustok_core::{PermissionScope, SecurityContext, events::TransactionalEventBus};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, TransactionTrait,
};
use uuid::Uuid;

use crate::dto::{TaxonomyScopeType, TaxonomyTermKind};
use crate::entities::{taxonomy_term, taxonomy_term_translation};
use crate::error::{TaxonomyError, TaxonomyResult};
use crate::services::TaxonomyService;
use crate::translation_evidence::{TranslationChangeEvidence, record_translation_change_in_tx};

/// Host-supplied cleanup for capability-owned data attached to a canonical Category.
///
/// Taxonomy owns the Category hard-delete transaction, but it does not know or import the
/// capability that stores optional extension values. The host injects that cleanup here so
/// attached rows are removed before the owner row is deleted and the whole operation commits
/// atomically.
#[async_trait]
pub trait TaxonomyCategoryDeleteCleanupPort<E = TaxonomyError>: Send + Sync {
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<(), E>;
}

impl TaxonomyService {
    /// Hard-delete one global canonical Category together with host-owned attached capability data.
    /// Module-owned categories must use the explicitly scoped owner command.
    ///
    /// Category transports must use this path rather than the generic term delete whenever the
    /// Category participates in attached capabilities such as Flex.
    pub async fn delete_category_with_cleanup(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        cleanup: &dyn TaxonomyCategoryDeleteCleanupPort,
    ) -> TaxonomyResult<()> {
        if matches!(
            security.get_scope(Resource::Taxonomy, Action::Delete),
            PermissionScope::None
        ) {
            return Err(TaxonomyError::forbidden("Permission denied"));
        }

        self.delete_category_with_cleanup_inner(
            tenant_id,
            category_id,
            None,
            security.user_id,
            cleanup,
        )
        .await
    }

    /// Hard-delete a Category owned by a module that already authorized its consumer command.
    ///
    /// This is the delete counterpart to the transaction-bound module Category owner-sync APIs:
    /// the consumer remains the permission owner while Taxonomy validates the exact module scope
    /// and owns the canonical delete transaction. Host cleanup still runs before the canonical
    /// term is removed, so capability data and consumer cleanup can participate atomically.
    pub async fn delete_module_category_with_cleanup<E>(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        module_scope: &str,
        cleanup: &dyn TaxonomyCategoryDeleteCleanupPort<E>,
    ) -> Result<(), E>
    where
        E: From<TaxonomyError> + Send,
    {
        let module_scope = module_scope.trim().to_ascii_lowercase();
        if module_scope.is_empty() {
            return Err(TaxonomyError::validation(
                "Category module-owner delete requires a non-empty module scope",
            )
            .into());
        }

        self.delete_category_with_cleanup_inner(
            tenant_id,
            category_id,
            Some(module_scope.as_str()),
            None,
            cleanup,
        )
        .await
    }

    async fn delete_category_with_cleanup_inner<E>(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        module_scope: Option<&str>,
        actor_id: Option<Uuid>,
        cleanup: &dyn TaxonomyCategoryDeleteCleanupPort<E>,
    ) -> Result<(), E>
    where
        E: From<TaxonomyError> + Send,
    {
        let txn = self.database().begin().await.map_err(TaxonomyError::from)?;
        delete_category_in_tx(
            &txn,
            tenant_id,
            category_id,
            module_scope,
            None,
            actor_id,
            self.event_bus(),
            cleanup,
        )
        .await?;
        txn.commit().await.map_err(TaxonomyError::from)?;
        Ok(())
    }
}

/// Delete one already-authorized module Category leaf in the caller's transaction.
/// The exact positive revision is compared before evidence or cleanup. The
/// caller must roll back the entire transaction on any error, including cleanup
/// refusal. This is not generic Taxonomy authorization.
pub async fn delete_module_leaf_category_in_tx<E>(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    module_scope: &str,
    expected_owner_revision: i64,
    cleanup: &dyn TaxonomyCategoryDeleteCleanupPort<E>,
) -> Result<(), E>
where
    E: From<TaxonomyError> + Send,
{
    let module_scope = module_scope.trim().to_ascii_lowercase();
    if module_scope.is_empty() || expected_owner_revision <= 0 {
        return Err(
            TaxonomyError::validation("Invalid module category delete scope or revision").into(),
        );
    }
    delete_category_in_tx(
        txn,
        tenant_id,
        category_id,
        Some(module_scope.as_str()),
        Some(expected_owner_revision),
        None,
        None,
        cleanup,
    )
    .await
}

async fn delete_category_in_tx<E>(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    module_scope: Option<&str>,
    expected_leaf_revision: Option<i64>,
    actor_id: Option<Uuid>,
    events: Option<&TransactionalEventBus>,
    cleanup: &dyn TaxonomyCategoryDeleteCleanupPort<E>,
) -> Result<(), E>
where
    E: From<TaxonomyError> + Send,
{
    crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?;

    let mut term_query = taxonomy_term::Entity::find_by_id(category_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category));
    if let Some(module_scope) = module_scope {
        term_query = term_query
            .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
            .filter(taxonomy_term::Column::ScopeValue.eq(module_scope));
    }
    let term = term_query
        .lock_exclusive()
        .one(txn)
        .await
        .map_err(TaxonomyError::from)?
        .ok_or(TaxonomyError::TermNotFound(category_id))?;
    if module_scope.is_none() && term.scope_type == TaxonomyScopeType::Module {
        return Err(TaxonomyError::forbidden(
            "Module-owned Categories must be deleted by their owning module",
        )
        .into());
    }
    let media_deletion = crate::category_presentation::CategoryMediaDeletion::capture_in_tx(
        txn,
        tenant_id,
        category_id,
        actor_id,
        events,
    )
    .await?;
    if let Some(expected) = expected_leaf_revision {
        if term.revision != expected {
            return Err(
                TaxonomyError::conflict("Category owner revision changed before deletion").into(),
            );
        }
        let scope = module_scope.ok_or_else(|| {
            TaxonomyError::validation("Module scope is required for leaf deletion")
        })?;
        crate::delete_module_category_placement_and_compact_in_tx(
            txn,
            tenant_id,
            category_id,
            scope,
        )
        .await?;
    }
    let translations = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TermId.eq(category_id))
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .all(txn)
        .await
        .map_err(TaxonomyError::from)?;
    let deletion_translation = translations.iter().min_by(|left, right| {
        left.locale
            .cmp(&right.locale)
            .then_with(|| left.id.cmp(&right.id))
    });
    let locale = deletion_translation
        .map(|translation| translation.locale.as_str())
        .unwrap_or(PLATFORM_FALLBACK_LOCALE);
    let target_revision = deletion_translation
        .map(|translation| translation.revision)
        .unwrap_or_default();
    let resource_revision = term
        .revision
        .checked_add(1)
        .filter(|revision| term.revision > 0 && *revision > 0)
        .ok_or_else(|| {
            TaxonomyError::conflict(format!(
                "taxonomy term {} has an invalid or exhausted resource revision",
                term.id
            ))
        })?;

    record_translation_change_in_tx(
        txn,
        TranslationChangeEvidence {
            tenant_id,
            term_id: category_id,
            locale,
            resource_revision,
            target_revision,
            operation: "delete",
        },
    )
    .await?;
    cleanup.cleanup_in_tx(txn, tenant_id, category_id).await?;

    let mut delete_query = taxonomy_term::Entity::delete_many()
        .filter(taxonomy_term::Column::Id.eq(category_id))
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category))
        .filter(taxonomy_term::Column::Revision.eq(term.revision));
    if let Some(module_scope) = module_scope {
        delete_query = delete_query
            .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
            .filter(taxonomy_term::Column::ScopeValue.eq(module_scope));
    }
    let deleted = delete_query.exec(txn).await.map_err(TaxonomyError::from)?;
    if deleted.rows_affected != 1 {
        return Err(TaxonomyError::conflict(
            "taxonomy Category changed before deletion could commit",
        )
        .into());
    }

    media_deletion.finish_in_tx(txn).await?;
    Ok(())
}
