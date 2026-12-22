//! Taxonomy operations for trusted embedded owners sharing its PostgreSQL/SQLite
//! connection. The caller's transaction is the consistency boundary; this is
//! not an RPC contract or an authority to change another module's terms.

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use rustok_api::PortContext;
use rustok_core::{SecurityContext, events::TransactionalEventBus};
use rustok_taxonomy_ports::{TaxonomyAttachedTagNamesReadPort, TaxonomyTermNamesReadPort};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::{
    PreparedCategoryMediaAssignments, PreparedModuleCategoryImage,
    SetTaxonomyModuleCategoryImageInput, TaxonomyCategoryMediaReferenceValidator,
    TaxonomyCategoryMediaRetentionPort, TaxonomyCategoryPresentation,
    TaxonomyModuleCategoryImageTarget, TaxonomyOwnerCategory, TaxonomyOwnerCategoryReader,
    TaxonomyResult, TaxonomyScopeType, TaxonomyService, TaxonomyTermKind,
};

/// Keep a consumer's live connection or uncommitted owner transaction intact.
#[derive(Clone, Copy)]
pub enum TaxonomyOwnerSnapshot<'a> {
    Connection(&'a DatabaseConnection),
    Transaction(&'a DatabaseTransaction),
}

/// Embedded contract used by Product and Groups. The host establishes the
/// tenant and module authority before calling; the owner verifies exact term
/// scope and Media write permissions in the corresponding operation.
#[async_trait]
pub trait EmbeddedTaxonomyOwnerPort:
    TaxonomyTermNamesReadPort + TaxonomyAttachedTagNamesReadPort
{
    async fn load_module_categories(
        &self,
        snapshot: TaxonomyOwnerSnapshot<'_>,
        tenant_id: Uuid,
        module: &str,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
        strict: bool,
    ) -> TaxonomyResult<Vec<TaxonomyOwnerCategory>>;

    /// May see names created earlier in the supplied uncommitted transaction.
    async fn read_term_names_on(
        &self,
        snapshot: TaxonomyOwnerSnapshot<'_>,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<HashMap<Uuid, String>>;

    /// Reuse canonical tags in caller order, committing or rolling back with
    /// the supplied aggregate transaction. Call before locking Taxonomy tag
    /// rows in that transaction: overlapping PostgreSQL batches serialize
    /// before resolving module-local or shared global terms.
    async fn ensure_module_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module: &str,
        locale: &str,
        labels: &[String],
    ) -> TaxonomyResult<Vec<Uuid>>;

    async fn read_module_category_image(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation>;

    async fn prepare_module_category_image<'a>(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'a>,
        input: SetTaxonomyModuleCategoryImageInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    ) -> TaxonomyResult<PreparedModuleCategoryImage<'a>>;

    async fn prepare_retained_module_category_media_assignments(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
        input: &SetTaxonomyModuleCategoryImageInput,
        context: PortContext,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<PreparedCategoryMediaAssignments>;
}

#[async_trait]
impl EmbeddedTaxonomyOwnerPort for TaxonomyService {
    async fn load_module_categories(
        &self,
        snapshot: TaxonomyOwnerSnapshot<'_>,
        tenant_id: Uuid,
        module: &str,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
        strict: bool,
    ) -> TaxonomyResult<Vec<TaxonomyOwnerCategory>> {
        async fn load<C: sea_orm::ConnectionTrait>(
            connection: &C,
            tenant_id: Uuid,
            module: &str,
            category_ids: Option<&[Uuid]>,
            locale: &str,
            fallback_locale: Option<&str>,
            strict: bool,
        ) -> TaxonomyResult<Vec<TaxonomyOwnerCategory>> {
            if strict {
                TaxonomyOwnerCategoryReader::load_scoped_categories_in_strict(
                    connection,
                    tenant_id,
                    TaxonomyScopeType::Module,
                    Some(module),
                    category_ids,
                    locale,
                    fallback_locale,
                )
                .await
            } else {
                TaxonomyOwnerCategoryReader::load_scoped_categories_in(
                    connection,
                    tenant_id,
                    TaxonomyScopeType::Module,
                    Some(module),
                    category_ids,
                    locale,
                    fallback_locale,
                )
                .await
            }
        }
        match snapshot {
            TaxonomyOwnerSnapshot::Connection(connection) => {
                load(
                    connection,
                    tenant_id,
                    module,
                    category_ids,
                    locale,
                    fallback_locale,
                    strict,
                )
                .await
            }
            TaxonomyOwnerSnapshot::Transaction(txn) => {
                load(
                    txn,
                    tenant_id,
                    module,
                    category_ids,
                    locale,
                    fallback_locale,
                    strict,
                )
                .await
            }
        }
    }

    async fn read_term_names_on(
        &self,
        snapshot: TaxonomyOwnerSnapshot<'_>,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<HashMap<Uuid, String>> {
        match snapshot {
            TaxonomyOwnerSnapshot::Connection(connection) => {
                self.resolve_term_names_in(connection, tenant_id, term_ids, locale, fallback_locale)
                    .await
            }
            TaxonomyOwnerSnapshot::Transaction(txn) => {
                self.resolve_term_names_in(txn, tenant_id, term_ids, locale, fallback_locale)
                    .await
            }
        }
    }

    async fn ensure_module_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module: &str,
        locale: &str,
        labels: &[String],
    ) -> TaxonomyResult<Vec<Uuid>> {
        self.ensure_terms_for_module_in_tx(
            txn,
            tenant_id,
            TaxonomyTermKind::Tag,
            module,
            locale,
            labels,
        )
        .await
    }

    async fn read_module_category_image(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        self.get_module_category_image_presentation(tenant_id, security, target)
            .await
    }

    async fn prepare_module_category_image<'a>(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'a>,
        input: SetTaxonomyModuleCategoryImageInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    ) -> TaxonomyResult<PreparedModuleCategoryImage<'a>> {
        TaxonomyService::prepare_module_category_image(
            self,
            tenant_id,
            security,
            target,
            input,
            media_validator,
        )
        .await
    }

    async fn prepare_retained_module_category_media_assignments(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
        input: &SetTaxonomyModuleCategoryImageInput,
        context: PortContext,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<PreparedCategoryMediaAssignments> {
        TaxonomyService::prepare_retained_module_category_media_assignments(
            self,
            tenant_id,
            security,
            target,
            input,
            context,
            media_validator,
            retention,
        )
        .await
    }
}

pub fn in_process_taxonomy_owner(
    db: DatabaseConnection,
    events: Option<TransactionalEventBus>,
) -> Arc<dyn EmbeddedTaxonomyOwnerPort> {
    Arc::new(match events {
        Some(events) => TaxonomyService::with_event_bus(db, events),
        None => TaxonomyService::new(db),
    })
}

/// Lock one module-owned Category for an aggregate write. Keep canonical
/// hierarchy -> term -> revision lock order on the caller's transaction.
pub async fn lock_module_category_revision_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    module: &str,
) -> TaxonomyResult<crate::TaxonomyCategoryOwnerRevision> {
    crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?;
    crate::lock_module_term_in_tx(
        txn,
        tenant_id,
        category_id,
        TaxonomyTermKind::Category,
        module,
    )
    .await?;
    crate::lock_category_owner_revision_in_tx(txn, tenant_id, category_id).await
}
