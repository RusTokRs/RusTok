use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

#[cfg(feature = "mod-accounting")]
use flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE;
#[cfg(feature = "mod-product")]
use flex::PRODUCT_ENTITY_TYPE;
#[allow(
    unused_imports,
    reason = "Imports conditionally consumed depending on activated module feature flags"
)]
use flex::{
    AttachedEntityRef, FlexMappedErrorKind, ORDER_ENTITY_TYPE, TAXONOMY_CATEGORY_ENTITY_TYPE,
    TOPIC_ENTITY_TYPE, USER_ENTITY_TYPE, delete_attached_localized_values,
    delete_generic_attached_values, load_exact_locale_values, load_generic_attached_schema,
    load_generic_attached_shared_values, load_localized_values_by_locale,
    lock_attached_translation_schema_in_tx, map_flex_error, merge_donor_flex_metadata,
    persist_localized_values, persist_prepared_generic_attached_values,
    prepare_attached_values_create, prepare_attached_values_update,
    prepare_generic_attached_values_update, record_flex_attached_translation_deleted_in_tx,
    resolve_attached_payload, resolve_generic_attached_values, split_donor_metadata,
};
use flex_ports::{FlexAttachedValuesTransactionPort, SharedFlexAttachedValuesTransactionPort};
use rustok_core::field_schema::{CustomFieldsSchema, FlexError};
type DonorValuesPort = SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>;

fn selected_donor_port(
    port: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
) -> ServerResult<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>> {
    port.ok_or_else(|| {
        Error::Message("Selected native Flex attached-value participant is unavailable".into())
    })
}

#[cfg(feature = "mod-product")]
use rustok_product_ports::{ProductAttachedValuesReadPort, ProductAttachedValuesWritePort};
#[cfg(feature = "mod-product")]
use std::sync::Arc;

use crate::error::{Error, Result as ServerResult};
use crate::services::order_field_service::OrderFieldService;
use crate::services::topic_field_service::TopicFieldService;
use crate::services::user_field_service::UserFieldService;

pub use flex::PreparedAttachedValuesWrite;

pub struct FlexAttachedValuesService;

impl FlexAttachedValuesService {
    pub async fn prepare_create(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<PreparedAttachedValuesWrite, FlexError> {
        let schema = load_schema(db, tenant_id, entity_type).await?;
        prepare_attached_values_create(schema, payload, locale)
    }

    pub async fn prepare_update(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        existing_metadata: &Value,
        payload: Option<Value>,
    ) -> Result<PreparedAttachedValuesWrite, FlexError> {
        let schema = load_schema(db, tenant_id, entity_type).await?;
        prepare_attached_values_update(
            db,
            AttachedEntityRef {
                tenant_id,
                entity_type,
                entity_id,
            },
            schema,
            locale,
            existing_metadata,
            payload,
        )
        .await
    }

    /// Prepare a user custom-field update against the caller's transaction.
    ///
    /// The user row must already be locked by the caller so localized values are
    /// read after the mutation fence, preventing concurrent patches from
    /// overwriting one another with stale locale snapshots.
    pub async fn prepare_user_update<C>(
        db: &C,
        tenant_id: Uuid,
        entity_id: Uuid,
        locale: &str,
        existing_metadata: &Value,
        payload: Option<Value>,
    ) -> Result<PreparedAttachedValuesWrite, FlexError>
    where
        C: ConnectionTrait,
    {
        let schema = UserFieldService::get_schema(db, tenant_id).await?;
        prepare_attached_values_update(
            db,
            AttachedEntityRef {
                tenant_id,
                entity_type: USER_ENTITY_TYPE,
                entity_id,
            },
            schema,
            locale,
            existing_metadata,
            payload,
        )
        .await
    }

    pub async fn resolve_merged_payload(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        shared_metadata: &Value,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> Result<Option<Value>, FlexError> {
        let schema = load_schema(db, tenant_id, entity_type).await?;
        resolve_attached_payload(
            db,
            AttachedEntityRef {
                tenant_id,
                entity_type,
                entity_id,
            },
            schema,
            shared_metadata,
            preferred_locale,
            tenant_default_locale,
        )
        .await
    }
    /// Explicit detached exact-locale mutation for a registered local donor.
    /// Serving GraphQL uses the same persistence path with transaction-bound
    /// lifecycle admission. Category retains its schema-generation/revision law.
    #[tracing::instrument(skip(db, payload), fields(tenant_id = %tenant_id, entity_type = %entity_type, entity_id = %entity_id, locale = %locale))]
    pub async fn update_registered_generic_values(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> ServerResult<()> {
        let (txn, user) = AttachedWriteAdmission::Detached
            .begin(db, tenant_id, entity_type, entity_id)
            .await
            .map_err(map_flex_host_error)?;
        let donor_values = flex::in_process_attached_values_transaction_port();
        Self::update_registered_generic_values_in_tx(
            txn,
            user,
            Some(donor_values.as_ref()),
            tenant_id,
            entity_type,
            entity_id,
            locale,
            payload,
        )
        .await
        .map(|_| ())
    }

    async fn update_registered_generic_values_in_tx(
        txn: sea_orm::DatabaseTransaction,
        user: Option<crate::models::users::Model>,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> ServerResult<Option<Value>> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let user = user.ok_or(Error::NotFound)?;
                let schema = UserFieldService::get_schema(&txn, tenant_id)
                    .await
                    .map_err(map_flex_host_error)?;
                let entity = attached_ref(tenant_id, entity_type, entity_id);
                let prepared = prepare_attached_values_update(
                    &txn,
                    entity,
                    schema.clone(),
                    locale,
                    &user.metadata,
                    payload,
                )
                .await
                .map_err(map_flex_host_error)?;

                let new_metadata = match prepared.metadata.as_ref() {
                    Some(flex_meta) => {
                        merge_donor_flex_metadata(&schema, &user.metadata, flex_meta)
                    }
                    None => user.metadata.clone(),
                };

                let mut active: crate::models::_entities::users::ActiveModel = user.into();
                active.metadata = sea_orm::ActiveValue::Set(new_metadata);
                active.updated_at = sea_orm::ActiveValue::Set(chrono::Utc::now().into());
                active.update(&txn).await?;

                if let (Some(loc), Some(values)) = (
                    prepared.locale.as_deref(),
                    prepared.localized_values.as_ref(),
                ) {
                    persist_localized_values(&txn, tenant_id, entity_type, entity_id, loc, values)
                        .await
                        .map_err(map_flex_host_error)?;
                }
            }
            #[cfg(feature = "mod-order")]
            ORDER_ENTITY_TYPE => {
                rustok_order::services::OrderService::update_flex_attached_values_in_tx(
                    &txn,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                    locale,
                    payload,
                )
                .await
                .map_err(map_flex_host_error)?;
            }
            #[cfg(feature = "mod-forum")]
            TOPIC_ENTITY_TYPE => {
                rustok_forum::services::TopicService::update_flex_attached_values_in_tx(
                    &txn,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                    locale,
                    payload,
                )
                .await
                .map_err(map_flex_host_error)?;
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                update_category_values_in_tx(&txn, tenant_id, entity_id, locale, payload).await?;
            }
            other => {
                return Err(Error::BadRequest(format!(
                    "generic Flex owner adapter is not registered for {other}"
                )));
            }
        }
        // Materialize the mutation result while the donor write fence is still
        // held. A post-commit read could return a concurrent patch or error
        // after the original write has already committed.
        let values = Self::resolve_registered_generic_values_in(
            &txn,
            donor_values,
            tenant_id,
            entity_type,
            entity_id,
            locale,
            locale,
        )
        .await?;
        txn.commit().await?;
        Ok(values)
    }

    pub async fn resolve_registered_generic_values(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> ServerResult<Option<Value>> {
        let donor_values = flex::in_process_attached_values_transaction_port();
        Self::resolve_registered_generic_values_with_port(
            db,
            Some(donor_values.as_ref()),
            tenant_id,
            entity_type,
            entity_id,
            preferred_locale,
            tenant_default_locale,
        )
        .await
    }

    async fn resolve_registered_generic_values_with_port(
        db: &DatabaseConnection,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> ServerResult<Option<Value>> {
        selected_local_donor_owner(entity_type).map_err(map_flex_host_error)?;
        let txn = super::read_snapshot::begin_read_snapshot(db).await?;
        let result = Self::resolve_registered_generic_values_in(
            &txn,
            donor_values,
            tenant_id,
            entity_type,
            entity_id,
            preferred_locale,
            tenant_default_locale,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }

    async fn resolve_registered_generic_values_in(
        db: &DatabaseTransaction,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> ServerResult<Option<Value>> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let schema = load_schema(db, tenant_id, entity_type)
                    .await
                    .map_err(map_flex_host_error)?;
                let user = crate::models::_entities::users::Entity::find_by_id(entity_id)
                    .filter(crate::models::_entities::users::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await?
                    .ok_or(Error::NotFound)?;
                resolve_attached_payload(
                    db,
                    attached_ref(tenant_id, entity_type, entity_id),
                    schema,
                    &user.metadata,
                    preferred_locale,
                    tenant_default_locale,
                )
                .await
                .map_err(map_flex_host_error)
            }
            #[cfg(feature = "mod-order")]
            ORDER_ENTITY_TYPE => {
                rustok_order::services::OrderService::read_flex_attached_values_on(
                    db,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                    preferred_locale,
                    tenant_default_locale,
                )
                .await
                .map_err(map_flex_host_error)
            }
            #[cfg(feature = "mod-forum")]
            TOPIC_ENTITY_TYPE => {
                rustok_forum::services::TopicService::read_flex_attached_values_on(
                    db,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                    preferred_locale,
                    tenant_default_locale,
                )
                .await
                .map_err(map_flex_host_error)
            }
            #[cfg(feature = "mod-accounting")]
            ACCOUNTING_DOCUMENT_ENTITY_TYPE => {
                let schema = load_schema(db, tenant_id, entity_type)
                    .await
                    .map_err(map_flex_host_error)?;
                rustok_accounting::document_fields::AccountingDocument {
                    tenant_id,
                    journal_id: entity_id,
                }
                .read_fields(db, &schema, preferred_locale, tenant_default_locale)
                .await
                .map_err(map_flex_host_error)
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                let schema = load_schema(db, tenant_id, entity_type)
                    .await
                    .map_err(map_flex_host_error)?;
                let exists = rustok_taxonomy::taxonomy_term_identity_exists(
                    db,
                    tenant_id,
                    rustok_taxonomy::TaxonomyTermKind::Category,
                    entity_id,
                )
                .await
                .map_err(map_taxonomy_owner_error)?;
                if !exists {
                    return Err(Error::NotFound);
                }
                resolve_generic_attached_values(
                    db,
                    attached_ref(tenant_id, entity_type, entity_id),
                    schema,
                    preferred_locale,
                    tenant_default_locale,
                )
                .await
                .map_err(map_flex_host_error)
            }
            other => Err(Error::BadRequest(format!(
                "generic Flex owner adapter is not registered for {other}"
            ))),
        }
    }

    #[tracing::instrument(skip(db), fields(tenant_id = %tenant_id, entity_type = %entity_type, entity_id = %entity_id))]
    pub async fn delete_registered_generic_values(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> ServerResult<()> {
        let (txn, user) = AttachedWriteAdmission::Detached
            .begin(db, tenant_id, entity_type, entity_id)
            .await
            .map_err(map_flex_host_error)?;
        let donor_values = flex::in_process_attached_values_transaction_port();
        Self::delete_registered_generic_values_in_tx(
            txn,
            user,
            Some(donor_values.as_ref()),
            tenant_id,
            entity_type,
            entity_id,
        )
        .await
    }

    async fn delete_registered_generic_values_in_tx(
        txn: sea_orm::DatabaseTransaction,
        user: Option<crate::models::users::Model>,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> ServerResult<()> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let user = user.ok_or(Error::NotFound)?;
                let schema = UserFieldService::get_schema(&txn, tenant_id)
                    .await
                    .map_err(map_flex_host_error)?;
                let (reserved, _) = split_donor_metadata(&schema, &user.metadata);
                let mut active: crate::models::_entities::users::ActiveModel = user.into();
                active.metadata = sea_orm::ActiveValue::Set(serde_json::Value::Object(reserved));
                active.updated_at = sea_orm::ActiveValue::Set(chrono::Utc::now().into());
                active.update(&txn).await?;

                delete_attached_localized_values(&txn, tenant_id, entity_type, entity_id)
                    .await
                    .map_err(map_flex_host_error)?;
                txn.commit().await?;
                Ok(())
            }
            #[cfg(feature = "mod-order")]
            ORDER_ENTITY_TYPE => {
                rustok_order::services::OrderService::delete_flex_attached_values_in_tx(
                    &txn,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                )
                .await
                .map_err(map_flex_host_error)?;
                txn.commit().await?;
                Ok(())
            }
            #[cfg(feature = "mod-forum")]
            TOPIC_ENTITY_TYPE => {
                rustok_forum::services::TopicService::delete_flex_attached_values_in_tx(
                    &txn,
                    selected_donor_port(donor_values)?,
                    tenant_id,
                    entity_id,
                )
                .await
                .map_err(map_flex_host_error)?;
                txn.commit().await?;
                Ok(())
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                delete_category_values_in_tx(txn, tenant_id, entity_id).await
            }
            other => Err(Error::BadRequest(format!(
                "generic Flex owner adapter is not registered for {other}"
            ))),
        }
    }

    pub async fn persist_localized_values<C>(
        db: &C,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        values: &Value,
    ) -> Result<(), FlexError>
    where
        C: ConnectionTrait,
    {
        persist_localized_values(db, tenant_id, entity_type, entity_id, locale, values).await
    }

    #[tracing::instrument(skip(db), fields(tenant_id = %tenant_id, entity_type = %entity_type, entity_id = %entity_id))]
    pub async fn delete_localized_values<C>(
        db: &C,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<u64, FlexError>
    where
        C: ConnectionTrait,
    {
        delete_attached_localized_values(db, tenant_id, entity_type, entity_id).await
    }
}

#[cfg(feature = "mod-taxonomy")]
async fn update_category_values_in_tx(
    txn: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    entity_id: Uuid,
    locale: &str,
    payload: Option<Value>,
) -> ServerResult<()> {
    let entity_type = TAXONOMY_CATEGORY_ENTITY_TYPE;
    let schema = lock_attached_translation_schema_in_tx(txn, tenant_id, entity_type)
        .await
        .map_err(map_flex_host_error)?;
    let owner = rustok_taxonomy::lock_category_owner_revision_in_tx(txn, tenant_id, entity_id)
        .await
        .map_err(map_taxonomy_owner_error)?;
    let entity = attached_ref(tenant_id, entity_type, entity_id);
    let before_shared = load_generic_attached_shared_values(txn, entity.clone())
        .await
        .map_err(map_flex_host_error)?;
    let prepared =
        prepare_generic_attached_values_update(txn, entity.clone(), schema.schema, locale, payload)
            .await
            .map_err(map_flex_host_error)?;
    let before_localized = match prepared.locale.as_deref() {
        Some(locale) if prepared.localized_values.is_some() => {
            load_exact_locale_values(txn, tenant_id, entity_type, entity_id, locale)
                .await
                .map_err(map_flex_host_error)?
        }
        _ => None,
    };
    let changed = prepared_write_changed(&before_shared, before_localized.as_ref(), &prepared);
    if changed {
        persist_prepared_generic_attached_values(txn, entity, &prepared)
            .await
            .map_err(map_flex_host_error)?;
        rustok_taxonomy::advance_category_owner_revision_in_tx(
            txn,
            tenant_id,
            entity_id,
            owner.revision,
        )
        .await
        .map_err(map_taxonomy_owner_error)?;
    }
    Ok(())
}

#[cfg(feature = "mod-taxonomy")]
async fn delete_category_values_in_tx(
    txn: sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    entity_id: Uuid,
) -> ServerResult<()> {
    let entity_type = TAXONOMY_CATEGORY_ENTITY_TYPE;
    let owner = rustok_taxonomy::lock_category_owner_revision_in_tx(&txn, tenant_id, entity_id)
        .await
        .map_err(map_taxonomy_owner_error)?;
    let entity = attached_ref(tenant_id, entity_type, entity_id);
    let before_shared = load_generic_attached_shared_values(&txn, entity.clone())
        .await
        .map_err(map_flex_host_error)?;
    let before_localized = load_localized_values_by_locale(&txn, tenant_id, entity_type, entity_id)
        .await
        .map_err(map_flex_host_error)?;
    let changed = !normalized_object(Some(&before_shared))
        .as_object()
        .is_some_and(|map| map.is_empty())
        || !before_localized.is_empty();

    // Always clean capability rows, including any legacy-invalid locale rows
    // hidden by normalized read helpers. Only owner-visible semantic state bumps
    // the Category revision.
    delete_generic_attached_values(&txn, entity)
        .await
        .map_err(map_flex_host_error)?;
    if changed {
        rustok_taxonomy::advance_category_owner_revision_in_tx(
            &txn,
            tenant_id,
            entity_id,
            owner.revision,
        )
        .await
        .map_err(map_taxonomy_owner_error)?;
    }
    txn.commit().await?;
    Ok(())
}

#[derive(Clone)]
enum AttachedWriteAdmission {
    Detached,
    #[cfg(feature = "mod-flex")]
    Serving(Option<rustok_core::ModuleRegistry>),
}

fn selected_local_donor_owner(entity_type: &str) -> Result<&'static str, FlexError> {
    match entity_type {
        USER_ENTITY_TYPE => {}
        #[cfg(feature = "mod-order")]
        ORDER_ENTITY_TYPE => {}
        #[cfg(feature = "mod-forum")]
        TOPIC_ENTITY_TYPE => {}
        #[cfg(feature = "mod-accounting")]
        ACCOUNTING_DOCUMENT_ENTITY_TYPE => {}
        #[cfg(feature = "mod-taxonomy")]
        TAXONOMY_CATEGORY_ENTITY_TYPE => {}
        other => return Err(FlexError::UnknownEntityType(other.into())),
    }
    flex::entity_type::attached_donor_module_slug(entity_type)
        .ok_or_else(|| FlexError::UnknownEntityType(entity_type.into()))
}

impl AttachedWriteAdmission {
    async fn begin(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<
        (
            sea_orm::DatabaseTransaction,
            Option<crate::models::users::Model>,
        ),
        FlexError,
    > {
        use super::effective_module_policy::{
            admit_flex_write_in_transaction, begin_flex_write_tenant, begin_governed_flex_write,
        };

        let owner = selected_local_donor_owner(entity_type)?;
        let registry: Option<&rustok_core::ModuleRegistry> = match self {
            Self::Detached => None,
            #[cfg(feature = "mod-flex")]
            Self::Serving(Some(registry)) => Some(registry),
            #[cfg(feature = "mod-flex")]
            Self::Serving(None) => {
                return Err(FlexError::Database(
                    "Flex attached write authority is unavailable".into(),
                ));
            }
        };
        let txn = match registry {
            // Auth operations already acquire the user fence before Modules
            // policy. Inverting that edge would deadlock with user administration.
            Some(_) if entity_type == USER_ENTITY_TYPE => {
                begin_flex_write_tenant(db, tenant_id, false).await?
            }
            Some(registry) => {
                begin_governed_flex_write(db, registry, tenant_id, Some(owner), false).await?
            }
            None => db
                .begin()
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?,
        };
        if entity_type != USER_ENTITY_TYPE {
            return Ok((txn, None));
        }

        let admitted = async {
            let user =
                crate::services::auth_lifecycle::AuthLifecycleService::lock_user_for_mutation(
                    &txn, tenant_id, entity_id,
                )
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?
                .ok_or(FlexError::NotFound(entity_id))?;
            if let Some(registry) = registry {
                admit_flex_write_in_transaction(db, &txn, registry, tenant_id, Some(owner)).await?;
            }
            Ok(user)
        }
        .await;
        match admitted {
            Ok(user) => Ok((txn, Some(user))),
            Err(error) => {
                txn.rollback().await.map_err(|rollback| {
                    FlexError::Database(format!(
                        "{error}; Flex user admission rollback failed: {rollback}"
                    ))
                })?;
                Err(error)
            }
        }
    }
}

#[derive(Clone)]
#[cfg(feature = "mod-flex")]
pub struct FlexAttachedValuesGraphqlAdapter {
    db: DatabaseConnection,
    write_admission: AttachedWriteAdmission,
    donor_values: Option<DonorValuesPort>,
    #[cfg(feature = "mod-product")]
    product_read: Option<Arc<dyn ProductAttachedValuesReadPort>>,
    #[cfg(feature = "mod-product")]
    product_write: Option<(
        rustok_product::ProductCatalogCommandProfile,
        Arc<dyn ProductAttachedValuesWritePort>,
    )>,
}

#[cfg(feature = "mod-flex")]
impl FlexAttachedValuesGraphqlAdapter {
    /// Explicit detached adapter for isolated persistence and port fixtures.
    /// Serving local attached mutations must bind the host's lifecycle authority.
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            write_admission: AttachedWriteAdmission::Detached,
            donor_values: Some(flex::in_process_attached_values_transaction_port()),
            #[cfg(feature = "mod-product")]
            product_read: None,
            #[cfg(feature = "mod-product")]
            product_write: None,
        }
    }

    pub(crate) fn new_governed(
        db: DatabaseConnection,
        registry: Option<rustok_core::ModuleRegistry>,
    ) -> Self {
        Self {
            db,
            write_admission: AttachedWriteAdmission::Serving(registry),
            donor_values: None,
            #[cfg(feature = "mod-product")]
            product_read: None,
            #[cfg(feature = "mod-product")]
            product_write: None,
        }
    }

    pub fn with_donor_values_port(mut self, port: Option<DonorValuesPort>) -> Self {
        self.donor_values = port;
        self
    }

    #[cfg(feature = "mod-product")]
    pub fn with_product_ports(
        mut self,
        read: Option<Arc<dyn ProductAttachedValuesReadPort>>,
        write: Option<(
            rustok_product::ProductCatalogCommandProfile,
            Arc<dyn ProductAttachedValuesWritePort>,
        )>,
    ) -> Self {
        self.product_read = read;
        self.product_write = write;
        self
    }
}

#[async_trait::async_trait]
#[cfg(feature = "mod-flex")]
impl flex::graphql::AttachedValuesGraphqlPort for FlexAttachedValuesGraphqlAdapter {
    async fn resolve_values(
        &self,
        context: rustok_api::PortContext,
        entity_type: &str,
        entity_id: Uuid,
        tenant_default_locale: &str,
    ) -> Result<Option<Value>, FlexError> {
        #[cfg(feature = "mod-product")]
        if entity_type == PRODUCT_ENTITY_TYPE {
            return self
                .product_read
                .as_ref()
                .ok_or_else(product_values_unavailable)?
                .read_attached_values(context, entity_id, tenant_default_locale)
                .await
                .map_err(|error| map_product_attached_error(error, entity_id));
        }
        let tenant_id = attached_values_tenant(&context)?;
        FlexAttachedValuesService::resolve_registered_generic_values_with_port(
            &self.db,
            self.donor_values.as_deref(),
            tenant_id,
            entity_type,
            entity_id,
            &context.locale,
            tenant_default_locale,
        )
        .await
        .map_err(|error| map_host_error_to_flex(error, entity_id))
    }

    async fn update_values(
        &self,
        context: rustok_api::PortContext,
        entity_type: &str,
        entity_id: Uuid,
        payload: Option<Value>,
    ) -> Result<Option<Value>, flex::graphql::AttachedValuesCommandError> {
        #[cfg(feature = "mod-product")]
        if entity_type == PRODUCT_ENTITY_TYPE {
            let (profile, port) = self
                .product_write
                .as_ref()
                .ok_or_else(product_values_unavailable)?;
            let context =
                product_write_context(context, *profile, entity_id, "update_attached_values")?;
            return port
                .update_attached_values(context, entity_id, payload)
                .await
                .map_err(Into::into);
        }
        let tenant_id = attached_values_tenant(&context)?;
        let locale = &context.locale;
        #[cfg(feature = "mod-accounting")]
        if entity_type == ACCOUNTING_DOCUMENT_ENTITY_TYPE {
            let actor = accounting_actor(&context)?;
            let (txn, _) = self
                .write_admission
                .begin(&self.db, tenant_id, entity_type, entity_id)
                .await?;
            let lease =
                lock_attached_translation_schema_in_tx(&txn, tenant_id, entity_type).await?;
            let values = rustok_accounting::document_fields::AccountingDocument {
                tenant_id,
                journal_id: entity_id,
            }
            .update_fields(&txn, actor, lease.schema, locale, payload)
            .await?;
            txn.commit().await.map_err(accounting_annotation_db_error)?;
            return Ok(values);
        }
        let (txn, user) = self
            .write_admission
            .begin(&self.db, tenant_id, entity_type, entity_id)
            .await?;
        FlexAttachedValuesService::update_registered_generic_values_in_tx(
            txn,
            user,
            self.donor_values.as_deref(),
            tenant_id,
            entity_type,
            entity_id,
            locale,
            payload,
        )
        .await
        .map_err(|error| map_host_error_to_flex(error, entity_id).into())
    }

    async fn delete_values(
        &self,
        context: rustok_api::PortContext,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<(), flex::graphql::AttachedValuesCommandError> {
        #[cfg(feature = "mod-product")]
        if entity_type == PRODUCT_ENTITY_TYPE {
            let (profile, port) = self
                .product_write
                .as_ref()
                .ok_or_else(product_values_unavailable)?;
            let context =
                product_write_context(context, *profile, entity_id, "delete_attached_values")?;
            return port
                .delete_attached_values(context, entity_id)
                .await
                .map_err(Into::into);
        }
        let tenant_id = attached_values_tenant(&context)?;
        #[cfg(feature = "mod-accounting")]
        if entity_type == ACCOUNTING_DOCUMENT_ENTITY_TYPE {
            let actor = accounting_actor(&context)?;
            let (txn, _) = self
                .write_admission
                .begin(&self.db, tenant_id, entity_type, entity_id)
                .await?;
            rustok_accounting::document_fields::AccountingDocument {
                tenant_id,
                journal_id: entity_id,
            }
            .clear_fields(&txn, actor)
            .await?;
            txn.commit().await.map_err(accounting_annotation_db_error)?;
            return Ok(());
        }
        let (txn, user) = self
            .write_admission
            .begin(&self.db, tenant_id, entity_type, entity_id)
            .await?;
        FlexAttachedValuesService::delete_registered_generic_values_in_tx(
            txn,
            user,
            self.donor_values.as_deref(),
            tenant_id,
            entity_type,
            entity_id,
        )
        .await
        .map_err(|error| map_host_error_to_flex(error, entity_id).into())
    }
}

#[cfg(feature = "mod-accounting")]
#[cfg(feature = "mod-flex")]
fn accounting_actor(context: &rustok_api::PortContext) -> Result<Uuid, rustok_api::PortError> {
    use rustok_api::{PortActorKind, PortError};
    if context.actor.kind != PortActorKind::User {
        return Err(PortError::forbidden(
            "accounting.actor_required",
            "Accounting annotations require a user",
        ));
    }
    context
        .actor
        .id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::forbidden(
                "accounting.actor_required",
                "Accounting annotations require a user",
            )
        })
}

#[cfg(feature = "mod-accounting")]
#[cfg(feature = "mod-flex")]
fn accounting_annotation_db_error(_: sea_orm::DbErr) -> FlexError {
    FlexError::Database("accounting document annotations are unavailable".into())
}

#[cfg(feature = "mod-flex")]
fn attached_values_tenant(context: &rustok_api::PortContext) -> Result<Uuid, FlexError> {
    Uuid::parse_str(&context.tenant_id)
        .map_err(|_| FlexError::Database("Invalid attached values tenant context".into()))
}

#[cfg(feature = "mod-product")]
#[cfg(feature = "mod-flex")]
fn product_write_context(
    mut context: rustok_api::PortContext,
    profile: rustok_product::ProductCatalogCommandProfile,
    product_id: Uuid,
    operation: &str,
) -> Result<rustok_api::PortContext, flex::graphql::AttachedValuesCommandError> {
    use rustok_api::PortError;
    let tenant_id = attached_values_tenant(&context)?;
    let actor_id = Uuid::parse_str(&context.actor.id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation("product.actor_id_invalid", "Product actor is invalid")
        })?;
    let key = match context.idempotency_key.take() {
        Some(key) if (1..=191).contains(&key.trim().len()) => key,
        Some(_) => {
            return Err(PortError::validation(
                "product.idempotency_invalid",
                "idempotencyKey must contain 1 to 191 bytes",
            )
            .into());
        }
        None if profile == rustok_product::ProductCatalogCommandProfile::EmbeddedNative => {
            Uuid::new_v4().to_string()
        }
        None => {
            return Err(PortError::validation(
                "port.idempotency_key_required",
                "idempotencyKey is required for remote Product writes",
            )
            .into());
        }
    };
    let namespace = match context.actor.kind {
        rustok_api::PortActorKind::User => "flex-product-user",
        rustok_api::PortActorKind::Service => "flex-product-service",
        rustok_api::PortActorKind::System => {
            return Err(PortError::forbidden(
                "product.actor_invalid",
                "Product attached values require an authenticated actor",
            )
            .into());
        }
    };
    Ok(context.with_idempotency_key(
        rustok_events_module::owner_operation_receipts::scoped_caller_idempotency_key(
            namespace,
            tenant_id,
            actor_id,
            operation,
            Some(product_id),
            &key,
        ),
    ))
}

#[cfg(feature = "mod-product")]
#[cfg(feature = "mod-flex")]
fn product_values_unavailable() -> FlexError {
    FlexError::Database(
        "Product attached values are unavailable in the selected deployment".to_owned(),
    )
}

#[cfg(feature = "mod-product")]
#[cfg(feature = "mod-flex")]
fn map_product_attached_error(error: rustok_api::PortError, product_id: Uuid) -> FlexError {
    match error.kind {
        rustok_api::PortErrorKind::NotFound => FlexError::NotFound(product_id),
        rustok_api::PortErrorKind::Validation => FlexError::UnknownEntityType(error.message),
        _ => FlexError::Database(error.message),
    }
}

#[cfg(test)]
#[cfg(feature = "mod-flex")]
mod local_write_admission_tests {
    use flex::graphql::{AttachedValuesCommandError, AttachedValuesGraphqlPort};

    use super::*;

    fn context(tenant_id: Uuid) -> rustok_api::PortContext {
        rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::system(),
            "en",
            "category-write-admission-test",
        )
    }

    async fn assert_denied(
        adapter: &FlexAttachedValuesGraphqlAdapter,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        expected: &str,
    ) {
        for error in [
            adapter
                .update_values(context(tenant_id), entity_type, entity_id, None)
                .await
                .unwrap_err(),
            adapter
                .delete_values(context(tenant_id), entity_type, entity_id)
                .await
                .unwrap_err(),
        ] {
            assert!(matches!(
                error,
                AttachedValuesCommandError::Flex(FlexError::Database(message)) if message == expected
            ));
        }
    }

    #[tokio::test]
    async fn attached_mutation_rolls_back_if_its_response_projection_fails() {
        use crate::models::{tenants, user_field_definitions, users};
        use rustok_migrations::SqliteTestMigrator as Migrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::Set;
        use serde_json::json;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Attached receipt", "attached-receipt")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "attached-receipt@example.com", "fixture")
            .insert(&db)
            .await
            .unwrap();
        let now = chrono::Utc::now().fixed_offset();
        let definition = user_field_definitions::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            field_key: Set("nickname".into()),
            field_type: Set("text".into()),
            label: Set(json!({"en": "Nickname"})),
            description: Set(None),
            is_localized: Set(false),
            is_required: Set(false),
            default_value: Set(None),
            validation: Set(None),
            position: Set(0),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .unwrap();
        let adapter = FlexAttachedValuesGraphqlAdapter::new(db.clone());
        let first = adapter
            .update_values(
                context(tenant.id),
                USER_ENTITY_TYPE,
                user.id,
                Some(json!({"nickname": "before"})),
            )
            .await
            .unwrap();
        assert_eq!(first, Some(json!({"nickname": "before"})));
        // Simulate a storage invariant failure encountered only after the
        // donor write: returning an error must roll back every effect.
        db.execute_unprepared(
            "CREATE TRIGGER attached_projection_failure AFTER UPDATE OF metadata ON users
             BEGIN UPDATE user_field_definitions SET field_type = 'invalid' WHERE tenant_id = NEW.tenant_id; END"
        ).await.unwrap();
        let error = adapter
            .update_values(
                context(tenant.id),
                USER_ENTITY_TYPE,
                user.id,
                Some(json!({"nickname": "after"})),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AttachedValuesCommandError::Flex(FlexError::Database(_))
        ));
        let stored = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.metadata.get("nickname"), Some(&json!("before")));
        let stored_definition = user_field_definitions::Entity::find_by_id(definition.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored_definition.field_type, "text");
        assert_eq!(
            adapter
                .resolve_values(context(tenant.id), USER_ENTITY_TYPE, user.id, "en")
                .await
                .unwrap(),
            first
        );
    }

    #[tokio::test]
    async fn serving_local_writes_fail_before_storage_without_authority() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(db, None);
        for entity_type in [
            USER_ENTITY_TYPE,
            #[cfg(feature = "mod-order")]
            ORDER_ENTITY_TYPE,
            #[cfg(feature = "mod-forum")]
            TOPIC_ENTITY_TYPE,
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE,
        ] {
            assert_denied(
                &adapter,
                Uuid::new_v4(),
                entity_type,
                Uuid::new_v4(),
                "Flex attached write authority is unavailable",
            )
            .await;
        }
    }

    #[tokio::test]
    async fn serving_user_writes_recheck_flex_after_identity_admission() {
        use crate::models::{_entities::tenant_modules, tenants, users};
        use rustok_migrations::SqliteTestMigrator as Migrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::Set;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("User Flex", "user-flex")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "flex-user@example.com", "fixture")
            .insert(&db)
            .await
            .unwrap();
        let mut manifest: crate::modules::ModulesManifest =
            toml::from_str(include_str!("../../../../modules.toml")).unwrap();
        manifest
            .modules
            .retain(|slug, _| matches!(slug.as_str(), "auth" | "flex"));
        manifest.settings.default_enabled = vec!["flex".into()];
        let snapshot =
            crate::services::platform_composition::PlatformCompositionService::manifest_snapshot_json(
                &manifest,
            )
            .unwrap();
        rustok_modules::ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(&snapshot, "user-flex-test")
            .await
            .unwrap();
        let registry = rustok_core::ModuleRegistry::new()
            .register(rustok_auth::AuthModule)
            .register(flex::FlexModule);
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(db.clone(), Some(registry));
        let (txn, locked_user) = adapter
            .write_admission
            .begin(&db, tenant.id, USER_ENTITY_TYPE, user.id)
            .await
            .expect("inherited Flex enablement");
        assert_eq!(locked_user.unwrap().id, user.id);
        txn.rollback().await.unwrap();

        let row = tenant_modules::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            module_slug: Set("flex".into()),
            enabled: Set(Some(false)),
            settings: Set(serde_json::json!({})),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(&db)
        .await
        .unwrap();
        assert_denied(
            &adapter,
            tenant.id,
            USER_ENTITY_TYPE,
            user.id,
            "Flex write denied by current module policy",
        )
        .await;
        let unchanged = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.metadata, user.metadata);
        assert_eq!(unchanged.updated_at, user.updated_at);
        tenant_modules::Entity::delete_by_id(row.id)
            .exec(&db)
            .await
            .unwrap();
        let (txn, _) = adapter
            .write_admission
            .begin(&db, tenant.id, USER_ENTITY_TYPE, user.id)
            .await
            .expect("restored inherited enablement");
        txn.rollback().await.unwrap();
    }

    #[cfg(feature = "mod-taxonomy")]
    #[tokio::test]
    async fn serving_category_writes_recheck_both_module_decisions() {
        use crate::models::{_entities::tenant_modules, tenants};
        use rustok_migrations::SqliteTestMigrator as Migrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::Set;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Category Flex", "category-flex")
            .insert(&db)
            .await
            .unwrap();
        let mut manifest: crate::modules::ModulesManifest =
            toml::from_str(include_str!("../../../../modules.toml")).unwrap();
        manifest
            .modules
            .retain(|slug, _| matches!(slug.as_str(), "flex" | "taxonomy" | "events"));
        manifest.settings.default_enabled = vec!["flex".into(), "taxonomy".into()];
        let snapshot =
            crate::services::platform_composition::PlatformCompositionService::manifest_snapshot_json(
                &manifest,
            )
            .unwrap();
        rustok_modules::ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(&snapshot, "category-flex-test")
            .await
            .unwrap();
        let registry = rustok_core::ModuleRegistry::new()
            .register(flex::FlexModule)
            .register(rustok_events_module::EventsModule)
            .register(rustok_taxonomy::TaxonomyModule);
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(db.clone(), Some(registry));

        // Establish that the fixture admits inherited/default enablement before testing denial.
        adapter
            .write_admission
            .begin(
                &db,
                tenant.id,
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                Uuid::new_v4(),
            )
            .await
            .expect("both modules enabled")
            .0
            .rollback()
            .await
            .unwrap();

        for slug in ["flex", "taxonomy"] {
            let row = tenant_modules::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant.id),
                module_slug: Set(slug.to_string()),
                enabled: Set(Some(false)),
                settings: Set(serde_json::json!({})),
                created_at: Set(chrono::Utc::now().into()),
                updated_at: Set(chrono::Utc::now().into()),
            }
            .insert(&db)
            .await
            .unwrap();
            assert_denied(
                &adapter,
                tenant.id,
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                Uuid::new_v4(),
                "Flex write denied by current module policy",
            )
            .await;
            tenant_modules::Entity::delete_by_id(row.id)
                .exec(&db)
                .await
                .unwrap();
            adapter
                .write_admission
                .begin(
                    &db,
                    tenant.id,
                    TAXONOMY_CATEGORY_ENTITY_TYPE,
                    Uuid::new_v4(),
                )
                .await
                .expect("restored inherited enablement")
                .0
                .rollback()
                .await
                .unwrap();
        }
    }
}

#[cfg(all(test, feature = "mod-product"))]
#[cfg(feature = "mod-flex")]
mod product_attached_values_tests {
    use flex::graphql::{AttachedValuesCommandError, AttachedValuesGraphqlPort};

    use super::*;

    #[test]
    fn remote_product_keys_are_required_and_scoped_to_authenticated_callers() {
        use rustok_api::{PortActor, PortContext};
        use rustok_product::ProductCatalogCommandProfile::{EmbeddedNative, External};
        let tenant = Uuid::new_v4();
        let product = Uuid::new_v4();
        let actor = Uuid::new_v4().to_string();
        let context =
            PortContext::new(tenant.to_string(), PortActor::user(&actor), "en", "request");
        let scope = |context, profile| {
            product_write_context(context, profile, product, "update_attached_values")
        };
        assert!(
            matches!(scope(context.clone(), External), Err(AttachedValuesCommandError::Owner(error)) if error.code == "port.idempotency_key_required")
        );
        assert!(
            scope(context.clone(), EmbeddedNative)
                .unwrap()
                .idempotency_key
                .is_some()
        );
        let scoped = scope(context.clone().with_idempotency_key("client-key"), External).unwrap();
        let mut retry = context.with_idempotency_key(" client-key ");
        retry.correlation_id = "second-request".into();
        assert_eq!(
            scope(retry.clone(), External).unwrap().idempotency_key,
            scoped.idempotency_key
        );
        retry.actor = PortActor::service(actor);
        assert_ne!(
            scope(retry, External).unwrap().idempotency_key,
            scoped.idempotency_key
        );
    }

    #[tokio::test]
    async fn missing_product_ports_fail_before_touching_local_storage() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let adapter = FlexAttachedValuesGraphqlAdapter::new(db);
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let context = rustok_api::PortContext::new(
            tenant.to_string(),
            rustok_api::PortActor::system(),
            "en",
            "test-attached-values",
        )
        .with_deadline(std::time::Duration::from_secs(5));

        let read_error = adapter
            .resolve_values(context.clone(), PRODUCT_ENTITY_TYPE, id, "en")
            .await
            .unwrap_err();
        assert!(matches!(read_error, FlexError::Database(_)));
        for error in [
            adapter
                .update_values(context.clone(), PRODUCT_ENTITY_TYPE, id, None)
                .await
                .unwrap_err(),
            adapter
                .delete_values(context, PRODUCT_ENTITY_TYPE, id)
                .await
                .unwrap_err(),
        ] {
            assert!(matches!(
                error,
                AttachedValuesCommandError::Flex(FlexError::Database(message))
                    if message == "Product attached values are unavailable in the selected deployment"
            ));
        }
    }
}

/// Host implementation of the Taxonomy-owned Category delete cleanup boundary.
///
/// Taxonomy controls the owner transaction and calls this port before deleting the Category row;
/// the host delegates only capability-owned attached rows to Flex.
#[cfg(feature = "mod-taxonomy")]
pub struct FlexTaxonomyCategoryDeleteCleanup;

#[cfg(feature = "mod-taxonomy")]
#[async_trait::async_trait]
impl rustok_taxonomy::TaxonomyCategoryDeleteCleanupPort for FlexTaxonomyCategoryDeleteCleanup {
    async fn cleanup_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> rustok_taxonomy::TaxonomyResult<()> {
        delete_generic_attached_values(
            txn,
            attached_ref(tenant_id, TAXONOMY_CATEGORY_ENTITY_TYPE, category_id),
        )
        .await
        .map_err(|error| {
            rustok_taxonomy::TaxonomyError::Database(sea_orm::DbErr::Custom(error.to_string()))
        })?;
        record_flex_attached_translation_deleted_in_tx(
            txn,
            tenant_id,
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
        )
        .await
        .map_err(|error| {
            rustok_taxonomy::TaxonomyError::Database(sea_orm::DbErr::Custom(error.to_string()))
        })?;
        Ok(())
    }
}

fn attached_ref<'a>(
    tenant_id: Uuid,
    entity_type: &'a str,
    entity_id: Uuid,
) -> AttachedEntityRef<'a> {
    AttachedEntityRef {
        tenant_id,
        entity_type,
        entity_id,
    }
}

#[cfg(feature = "mod-taxonomy")]
fn prepared_write_changed(
    before_shared: &Value,
    before_localized: Option<&Value>,
    prepared: &PreparedAttachedValuesWrite,
) -> bool {
    let desired_shared = normalized_object(prepared.metadata.as_ref());
    if normalized_object(Some(before_shared)) != desired_shared {
        return true;
    }
    match prepared.localized_values.as_ref() {
        Some(desired) => normalized_object(before_localized) != normalized_object(Some(desired)),
        None => false,
    }
}

#[cfg(feature = "mod-taxonomy")]
fn normalized_object(value: Option<&Value>) -> Value {
    Value::Object(
        value
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    )
}

#[cfg(feature = "mod-taxonomy")]
fn map_taxonomy_owner_error(error: rustok_taxonomy::TaxonomyError) -> Error {
    match error {
        rustok_taxonomy::TaxonomyError::TermNotFound(_) => Error::NotFound,
        rustok_taxonomy::TaxonomyError::Validation(message) => Error::BadRequest(message),
        rustok_taxonomy::TaxonomyError::Database(error) => Error::Database(error),
        error => Error::Message(format!("Taxonomy Flex owner mutation failed: {error}")),
    }
}

fn map_flex_host_error(error: FlexError) -> Error {
    let mapped = map_flex_error(error);
    match mapped.kind {
        FlexMappedErrorKind::Internal => Error::Message(mapped.message),
        FlexMappedErrorKind::NotFound => Error::NotFound,
        FlexMappedErrorKind::BadUserInput => Error::BadRequest(mapped.message),
    }
}

#[cfg(feature = "mod-flex")]
fn map_host_error_to_flex(error: Error, entity_id: Uuid) -> FlexError {
    match error {
        Error::NotFound => FlexError::NotFound(entity_id),
        Error::BadRequest(message) | Error::Validation(message) => {
            FlexError::UnknownEntityType(message)
        }
        error => FlexError::Database(error.to_string()),
    }
}

async fn load_schema<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
) -> Result<CustomFieldsSchema, FlexError> {
    match entity_type {
        USER_ENTITY_TYPE => UserFieldService::get_schema(db, tenant_id).await,
        ORDER_ENTITY_TYPE if cfg!(feature = "mod-order") => {
            OrderFieldService::get_schema(db, tenant_id).await
        }
        TOPIC_ENTITY_TYPE if cfg!(feature = "mod-forum") => {
            TopicFieldService::get_schema(db, tenant_id).await
        }
        #[cfg(feature = "mod-accounting")]
        ACCOUNTING_DOCUMENT_ENTITY_TYPE => {
            load_generic_attached_schema(db, tenant_id, entity_type).await
        }
        #[cfg(feature = "mod-taxonomy")]
        TAXONOMY_CATEGORY_ENTITY_TYPE => {
            load_generic_attached_schema(db, tenant_id, entity_type).await
        }
        other => Err(FlexError::UnknownEntityType(other.to_string())),
    }
}

#[cfg(test)]
mod selected_donor_schema_tests {
    use super::*;

    #[tokio::test]
    async fn unselected_donors_are_rejected_before_schema_storage_access() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite memory db");
        for (entity_type, selected) in [
            (ORDER_ENTITY_TYPE, cfg!(feature = "mod-order")),
            (TOPIC_ENTITY_TYPE, cfg!(feature = "mod-forum")),
            (
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                cfg!(feature = "mod-taxonomy"),
            ),
            (
                flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE,
                cfg!(feature = "mod-accounting"),
            ),
        ] {
            if !selected {
                assert!(matches!(
                    load_schema(&db, Uuid::new_v4(), entity_type).await,
                    Err(FlexError::UnknownEntityType(name)) if name == entity_type
                ));
            }
        }
    }
}
