#[cfg(feature = "mod-flex")]
use sea_orm::{ActiveModelTrait, TransactionTrait};
use sea_orm::{ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter};
use serde_json::Value;
use uuid::Uuid;

use flex::{FlexMappedErrorKind, map_flex_error};
use flex_ports::FlexAttachedValuesTransactionPort;
#[cfg(feature = "mod-flex")]
use flex_ports::SharedFlexAttachedValuesTransactionPort;
#[cfg(feature = "mod-taxonomy")]
use flex_ports::{
    FlexDonorId, FlexGenericScope, FlexGenericWriteKind,
    SharedFlexGenericAttachedValuesTransactionPort,
};
#[cfg(feature = "mod-accounting")]
use rustok_accounting_ports::ACCOUNTING_DOCUMENT_ENTITY_TYPE;
#[cfg(test)]
use rustok_core::field_schema::CustomFieldsSchema;
use rustok_core::field_schema::FlexError;
#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
use rustok_product_ports::PRODUCT_ENTITY_TYPE;
#[cfg(any(feature = "mod-taxonomy", test))]
use rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE;
#[cfg(feature = "mod-taxonomy")]
use rustok_taxonomy_ports::{SharedTaxonomyCategoryRevisionPort, verify_category_revision_batch};
const USER_ENTITY_TYPE: &str = "user";
#[cfg(any(feature = "mod-order", test))]
const ORDER_ENTITY_TYPE: &str = "order";
#[cfg(any(feature = "mod-forum", test))]
const TOPIC_ENTITY_TYPE: &str = "topic";
#[cfg(feature = "mod-flex")]
type DonorValuesPort = SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>;

#[cfg(feature = "mod-taxonomy")]
#[derive(Clone)]
pub struct CategoryFlexRuntime {
    storage: SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction>,
    owner: SharedTaxonomyCategoryRevisionPort<DatabaseTransaction>,
}
#[cfg(feature = "mod-taxonomy")]
impl CategoryFlexRuntime {
    pub fn new(
        storage: SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction>,
        owner: SharedTaxonomyCategoryRevisionPort<DatabaseTransaction>,
    ) -> Self {
        Self { storage, owner }
    }
}
#[cfg(feature = "mod-taxonomy")]
fn category_scope(tenant_id: Uuid, entity_id: Uuid) -> FlexGenericScope {
    FlexGenericScope {
        tenant_id,
        donor: FlexDonorId("taxonomy.category".into()),
        entity_id,
    }
}
#[cfg(feature = "mod-taxonomy")]
fn selected_category(runtime: Option<&CategoryFlexRuntime>) -> ServerResult<&CategoryFlexRuntime> {
    runtime
        .ok_or_else(|| Error::Message("Selected Category Flex/Taxonomy runtime unavailable".into()))
}
#[cfg(feature = "mod-taxonomy")]
fn category_port_error(error: rustok_api::PortError) -> Error {
    use rustok_api::PortErrorKind;
    match error.kind {
        PortErrorKind::NotFound => Error::NotFound,
        PortErrorKind::Validation => Error::BadRequest(error.message),
        PortErrorKind::Conflict => Error::Conflict(error.message),
        PortErrorKind::Forbidden => Error::Forbidden(error.message),
        _ => Error::Message(format!(
            "Category attached provider rejected the operation: {}",
            error.code
        )),
    }
}

#[cfg(any(feature = "mod-order", feature = "mod-forum"))]
fn selected_donor_port(
    port: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
) -> ServerResult<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>> {
    port.ok_or_else(|| {
        Error::Message("Selected native Flex attached-value participant is unavailable".into())
    })
}

#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
use rustok_product_ports::{ProductAttachedValuesReadPort, ProductAttachedValuesWritePort};
#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
use std::sync::Arc;

use crate::error::{Error, Result as ServerResult};
#[cfg(test)]
use crate::services::order_field_service::OrderFieldService;
#[cfg(test)]
use crate::services::topic_field_service::TopicFieldService;
use crate::services::user_field_service::UserFieldService;

pub use flex::PreparedAttachedValuesWrite;

pub struct FlexAttachedValuesService;

impl FlexAttachedValuesService {
    #[cfg(test)]
    pub async fn prepare_create(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<PreparedAttachedValuesWrite, FlexError> {
        let schema = load_schema(db, tenant_id, entity_type).await?;
        rustok_auth::user_flex::prepare_create(schema, payload, locale)
    }

    #[cfg(test)]
    pub async fn prepare_update(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        existing_metadata: &Value,
        payload: Option<Value>,
    ) -> Result<PreparedAttachedValuesWrite, FlexError> {
        if entity_type != USER_ENTITY_TYPE {
            return Err(FlexError::UnknownEntityType(entity_type.into()));
        }
        let txn = super::read_snapshot::begin_read_snapshot(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let schema = UserFieldService::get_schema(&txn, tenant_id).await?;
        let port = flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([
                ("auth", "user"),
                ("order", "order"),
                ("forum", "topic"),
            ])
            .expect("static fixture donor declarations"),
        );
        let prepared = rustok_auth::user_flex::prepare_update_in_tx(
            &txn,
            Some(port.as_ref()),
            tenant_id,
            entity_id,
            schema,
            locale,
            existing_metadata,
            payload,
        )
        .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(prepared)
    }

    #[cfg(feature = "mod-flex")]
    async fn update_registered_generic_values_in_tx(
        txn: sea_orm::DatabaseTransaction,
        user: Option<crate::models::users::Model>,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        #[cfg(feature = "mod-taxonomy")] category: Option<&CategoryFlexRuntime>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> ServerResult<Option<Value>> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let user = user.ok_or(Error::NotFound)?;
                flex::lock_field_definition_generation_in_tx(&txn)
                    .await
                    .map_err(map_flex_host_error)?;
                let schema = UserFieldService::get_schema(&txn, tenant_id)
                    .await
                    .map_err(map_flex_host_error)?;
                if let Some(payload) = &payload {
                    rustok_core::field_schema::attached_values::validate_explicit_field_patch(
                        &schema, payload,
                    )
                    .map_err(map_flex_host_error)?;
                }
                let prepared = rustok_auth::user_flex::prepare_update_in_tx(
                    &txn,
                    donor_values,
                    tenant_id,
                    entity_id,
                    schema,
                    locale,
                    &user.metadata,
                    payload,
                )
                .await
                .map_err(map_flex_host_error)?;
                let new_metadata = prepared
                    .metadata
                    .clone()
                    .unwrap_or_else(|| user.metadata.clone());
                let mut active: crate::models::_entities::users::ActiveModel = user.into();
                active.metadata = sea_orm::ActiveValue::Set(new_metadata);
                active.updated_at = sea_orm::ActiveValue::Set(chrono::Utc::now().into());
                active.update(&txn).await?;

                if let (Some(loc), Some(values)) = (
                    prepared.locale.as_deref(),
                    prepared.localized_values.as_ref(),
                ) {
                    rustok_auth::user_flex::persist_in_tx(
                        &txn,
                        donor_values,
                        tenant_id,
                        entity_id,
                        loc,
                        values,
                    )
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
                    rustok_api::StorageScope::try_from(tenant_id)
                        .map_err(|error| Error::BadRequest(error.message))?,
                    entity_id,
                    locale,
                    payload,
                )
                .await
                .map_err(map_flex_host_error)?;
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                update_category_values_in_tx(
                    &txn,
                    selected_category(category)?,
                    tenant_id,
                    entity_id,
                    locale,
                    payload,
                )
                .await?;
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
            #[cfg(feature = "mod-taxonomy")]
            category,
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

    pub(crate) async fn resolve_registered_generic_values_with_port(
        db: &DatabaseConnection,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        #[cfg(feature = "mod-taxonomy")] category: Option<&CategoryFlexRuntime>,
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
            #[cfg(feature = "mod-taxonomy")]
            category,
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
        #[cfg(feature = "mod-taxonomy")] category: Option<&CategoryFlexRuntime>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> ServerResult<Option<Value>> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let schema = UserFieldService::get_schema(db, tenant_id)
                    .await
                    .map_err(map_flex_host_error)?;
                let user = crate::models::_entities::users::Entity::find_by_id(entity_id)
                    .filter(crate::models::_entities::users::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await?
                    .ok_or(Error::NotFound)?;
                rustok_auth::user_flex::read_on(
                    db,
                    donor_values,
                    tenant_id,
                    entity_id,
                    &schema,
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
                    rustok_api::StorageScope::try_from(tenant_id)
                        .map_err(|error| Error::BadRequest(error.message))?,
                    entity_id,
                    preferred_locale,
                    rustok_api::StorageScope::try_from(tenant_default_locale)
                        .expect("fixture storage"),
                )
                .await
                .map_err(map_flex_host_error)
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                let runtime = selected_category(category)?;
                let scope = category_scope(tenant_id, entity_id);
                let owner = runtime
                    .owner
                    .read_on(db, tenant_id, &[entity_id])
                    .await
                    .map_err(category_port_error)?;
                verify_category_revision_batch(tenant_id, &[entity_id], &owner)
                    .map_err(category_port_error)?;
                if owner.len() != 1 {
                    return Err(Error::NotFound);
                }
                runtime
                    .storage
                    .read_on(db, &scope, preferred_locale, tenant_default_locale)
                    .await
                    .map_err(category_port_error)?
                    .verify(&scope, preferred_locale, tenant_default_locale)
                    .map_err(category_port_error)
            }
            other => Err(Error::BadRequest(format!(
                "generic Flex owner adapter is not registered for {other}"
            ))),
        }
    }

    #[cfg(feature = "mod-flex")]
    async fn delete_registered_generic_values_in_tx(
        txn: sea_orm::DatabaseTransaction,
        user: Option<crate::models::users::Model>,
        donor_values: Option<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        #[cfg(feature = "mod-taxonomy")] category: Option<&CategoryFlexRuntime>,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> ServerResult<()> {
        match entity_type {
            USER_ENTITY_TYPE => {
                let user = user.ok_or(Error::NotFound)?;
                flex::lock_field_definition_generation_in_tx(&txn)
                    .await
                    .map_err(map_flex_host_error)?;
                let schema = UserFieldService::get_schema(&txn, tenant_id)
                    .await
                    .map_err(map_flex_host_error)?;
                let reserved = rustok_auth::user_flex::reserved_metadata(&schema, &user.metadata);
                let mut active: crate::models::_entities::users::ActiveModel = user.into();
                active.metadata = sea_orm::ActiveValue::Set(reserved);
                active.updated_at = sea_orm::ActiveValue::Set(chrono::Utc::now().into());
                active.update(&txn).await?;
                rustok_auth::user_flex::clear_in_tx(&txn, donor_values, tenant_id, entity_id)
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
                    rustok_api::StorageScope::try_from(tenant_id)
                        .map_err(|error| Error::BadRequest(error.message))?,
                    entity_id,
                )
                .await
                .map_err(map_flex_host_error)?;
                txn.commit().await?;
                Ok(())
            }
            #[cfg(feature = "mod-taxonomy")]
            TAXONOMY_CATEGORY_ENTITY_TYPE => {
                delete_category_values_in_tx(
                    txn,
                    selected_category(category)?,
                    tenant_id,
                    entity_id,
                )
                .await
            }
            other => Err(Error::BadRequest(format!(
                "generic Flex owner adapter is not registered for {other}"
            ))),
        }
    }
}

#[cfg(all(feature = "mod-taxonomy", feature = "mod-flex"))]
async fn update_category_values_in_tx(
    txn: &DatabaseTransaction,
    runtime: &CategoryFlexRuntime,
    tenant_id: Uuid,
    entity_id: Uuid,
    locale: &str,
    payload: Option<Value>,
) -> ServerResult<()> {
    let scope = category_scope(tenant_id, entity_id);
    // Preserve schema generation -> Category owner row -> values -> revision.
    let fence = runtime
        .storage
        .lock_schema_in_tx(txn, &scope)
        .await
        .map_err(category_port_error)?;
    fence.verify(&scope).map_err(category_port_error)?;
    let owner = runtime
        .owner
        .lock_in_tx(txn, tenant_id, entity_id)
        .await
        .map_err(category_port_error)?;
    owner
        .verify(tenant_id, entity_id)
        .map_err(category_port_error)?;
    let locale = rustok_api::normalize_locale_tag(locale)
        .ok_or_else(|| Error::BadRequest("Invalid custom field locale".into()))?;
    let changed = runtime
        .storage
        .update_in_tx(txn, &scope, &fence, &locale, payload)
        .await
        .map_err(category_port_error)?
        .verify(&scope, FlexGenericWriteKind::Update, Some(&locale))
        .map_err(category_port_error)?;
    if changed {
        runtime
            .owner
            .advance_in_tx(txn, tenant_id, entity_id, owner.revision)
            .await
            .map_err(category_port_error)?
            .verify_advanced(tenant_id, entity_id, owner.revision)
            .map_err(category_port_error)?;
    }
    Ok(())
}

#[cfg(all(feature = "mod-taxonomy", feature = "mod-flex"))]
async fn delete_category_values_in_tx(
    txn: DatabaseTransaction,
    runtime: &CategoryFlexRuntime,
    tenant_id: Uuid,
    entity_id: Uuid,
) -> ServerResult<()> {
    let scope = category_scope(tenant_id, entity_id);
    let owner = runtime
        .owner
        .lock_in_tx(&txn, tenant_id, entity_id)
        .await
        .map_err(category_port_error)?;
    owner
        .verify(tenant_id, entity_id)
        .map_err(category_port_error)?;
    let changed = runtime
        .storage
        .clear_in_tx(&txn, &scope)
        .await
        .map_err(category_port_error)?
        .verify(&scope, FlexGenericWriteKind::Clear, None)
        .map_err(category_port_error)?;
    if changed {
        runtime
            .owner
            .advance_in_tx(&txn, tenant_id, entity_id, owner.revision)
            .await
            .map_err(category_port_error)?
            .verify_advanced(tenant_id, entity_id, owner.revision)
            .map_err(category_port_error)?;
    }
    txn.commit().await?;
    Ok(())
}

#[cfg(feature = "mod-flex")]
#[derive(Clone)]
enum AttachedWriteAdmission {
    Detached,
    Serving(
        Option<rustok_core::ModuleRegistry>,
        flex_ports::FlexDonorRegistry,
    ),
}

fn selected_local_donor_owner(entity_type: &str) -> Result<&'static str, FlexError> {
    // Host-owned historical adapters; the capability has no knowledge of them.
    match entity_type {
        USER_ENTITY_TYPE => Ok("auth"),
        #[cfg(feature = "mod-order")]
        ORDER_ENTITY_TYPE => Ok("order"),
        #[cfg(feature = "mod-forum")]
        TOPIC_ENTITY_TYPE => Ok("forum"),
        #[cfg(feature = "mod-accounting")]
        ACCOUNTING_DOCUMENT_ENTITY_TYPE => Ok("accounting"),
        #[cfg(feature = "mod-taxonomy")]
        TAXONOMY_CATEGORY_ENTITY_TYPE => Ok("taxonomy"),
        other => Err(FlexError::UnknownEntityType(other.into())),
    }
}

#[cfg(feature = "mod-flex")]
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

        let (registry, owner): (Option<&rustok_core::ModuleRegistry>, &'static str) = match self {
            Self::Detached => (None, selected_local_donor_owner(entity_type)?),
            Self::Serving(Some(registry), donors) => {
                let descriptor = donors
                    .get(entity_type)
                    .filter(|descriptor| registry.contains(descriptor.owner))
                    .ok_or_else(|| FlexError::UnknownEntityType(entity_type.into()))?;
                (Some(registry), descriptor.owner)
            }
            Self::Serving(None, _) => {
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
    #[cfg(feature = "mod-taxonomy")]
    category: Option<CategoryFlexRuntime>,
    #[cfg(feature = "mod-accounting")]
    accounting: Option<AccountingAnnotations>,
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
            donor_values: Some(flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([
                    ("auth", "user"),
                    ("order", "order"),
                    ("forum", "topic"),
                ])
                .expect("static fixture donor declarations"),
            )),
            #[cfg(feature = "mod-taxonomy")]
            category: Some(CategoryFlexRuntime::new(
                flex::in_process_registered_generic_attached_values_transaction_port(
                    detached_category_donors(),
                ),
                rustok_taxonomy::in_process_taxonomy_category_revision_port(),
            )),
            #[cfg(feature = "mod-accounting")]
            accounting: Some(rustok_accounting::in_process_document_annotations_port(
                flex::in_process_generic_schema_transaction_port(detached_accounting_donors()),
            )),
            #[cfg(feature = "mod-product")]
            product_read: None,
            #[cfg(feature = "mod-product")]
            product_write: None,
        }
    }

    pub(crate) fn new_governed(
        db: DatabaseConnection,
        registry: Option<rustok_core::ModuleRegistry>,
        donors: flex_ports::FlexDonorRegistry,
    ) -> Self {
        Self {
            db,
            write_admission: AttachedWriteAdmission::Serving(registry, donors),
            donor_values: None,
            #[cfg(feature = "mod-taxonomy")]
            category: None,
            #[cfg(feature = "mod-accounting")]
            accounting: None,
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

    #[cfg(feature = "mod-taxonomy")]
    pub fn with_category_runtime(mut self, runtime: Option<CategoryFlexRuntime>) -> Self {
        self.category = runtime;
        self
    }

    #[cfg(feature = "mod-accounting")]
    pub fn with_accounting_annotations(mut self, port: Option<AccountingAnnotations>) -> Self {
        self.accounting = port;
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
        #[cfg(feature = "mod-accounting")]
        if entity_type == ACCOUNTING_DOCUMENT_ENTITY_TYPE {
            let owner = selected_accounting(self.accounting.as_ref())
                .map_err(|e| accounting_read_error(e, entity_id))?;
            let scope = accounting_scope(tenant_id, entity_id);
            let tx = super::read_snapshot::begin_read_snapshot(&self.db)
                .await
                .map_err(|_| {
                    FlexError::Database("Accounting annotation snapshot unavailable".into())
                })?;
            let values = owner
                .read_on(&tx, scope, &context.locale, tenant_default_locale)
                .await
                .and_then(|proof| proof.verify(scope, &context.locale, tenant_default_locale))
                .map_err(|e| accounting_read_error(e, entity_id))?;
            tx.commit().await.map_err(accounting_annotation_db_error)?;
            return Ok(values);
        }
        FlexAttachedValuesService::resolve_registered_generic_values_with_port(
            &self.db,
            self.donor_values.as_deref(),
            #[cfg(feature = "mod-taxonomy")]
            self.category.as_ref(),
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
        let (txn, user) = self
            .write_admission
            .begin(&self.db, tenant_id, entity_type, entity_id)
            .await?;
        if let Err(error) = flex_ports::validate_exact_attached_locale(locale) {
            txn.rollback().await.map_err(|rollback| {
                FlexError::Database(format!(
                    "{error}; Flex locale admission rollback failed: {rollback}"
                ))
            })?;
            return Err(error.into());
        }
        #[cfg(feature = "mod-accounting")]
        if entity_type == ACCOUNTING_DOCUMENT_ENTITY_TYPE {
            let actor = accounting_actor(&context)?;

            let scope = accounting_scope(tenant_id, entity_id);
            let values = selected_accounting(self.accounting.as_ref())?
                .update_in_tx(&txn, scope, actor, locale, payload)
                .await?
                .verify(scope, actor, Some(locale))?;
            txn.commit().await.map_err(accounting_annotation_db_error)?;
            return Ok(values);
        }
        FlexAttachedValuesService::update_registered_generic_values_in_tx(
            txn,
            user,
            self.donor_values.as_deref(),
            #[cfg(feature = "mod-taxonomy")]
            self.category.as_ref(),
            tenant_id,
            entity_type,
            entity_id,
            locale,
            payload,
        )
        .await
        .map_err(|error| map_host_command_error(error, entity_id))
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
            let scope = accounting_scope(tenant_id, entity_id);
            selected_accounting(self.accounting.as_ref())?
                .clear_in_tx(&txn, scope, actor)
                .await?
                .verify(scope, actor, None)?;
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
            #[cfg(feature = "mod-taxonomy")]
            self.category.as_ref(),
            tenant_id,
            entity_type,
            entity_id,
        )
        .await
        .map_err(|error| map_host_command_error(error, entity_id))
    }
}

#[cfg(all(feature = "mod-accounting", feature = "mod-flex"))]
type AccountingAnnotations =
    rustok_accounting_ports::SharedAccountingDocumentAnnotationsPort<DatabaseTransaction>;

#[cfg(all(feature = "mod-accounting", feature = "mod-flex"))]
fn accounting_scope(
    tenant_id: Uuid,
    journal_id: Uuid,
) -> rustok_accounting_ports::AccountingAnnotationScope {
    rustok_accounting_ports::AccountingAnnotationScope {
        tenant_id,
        journal_id,
    }
}
#[cfg(all(feature = "mod-accounting", feature = "mod-flex"))]
fn selected_accounting(
    port: Option<&AccountingAnnotations>,
) -> Result<&AccountingAnnotations, rustok_api::PortError> {
    port.ok_or_else(|| {
        rustok_api::PortError::unavailable(
            "accounting.annotation_provider_unavailable",
            "Selected Accounting annotation provider is unavailable",
        )
    })
}
#[cfg(all(feature = "mod-accounting", feature = "mod-flex"))]
fn accounting_read_error(err: rustok_api::PortError, journal_id: Uuid) -> FlexError {
    match err.kind {
        rustok_api::PortErrorKind::NotFound => FlexError::NotFound(journal_id),
        _ => FlexError::Database(err.message),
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
    use sea_orm::ConnectionTrait;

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
        user_field_definitions::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            field_key: Set("localized_nickname".into()),
            field_type: Set("text".into()),
            label: Set(json!({"en": "Localized nickname"})),
            description: Set(None),
            is_localized: Set(true),
            is_required: Set(false),
            default_value: Set(None),
            validation: Set(None),
            position: Set(1),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .unwrap();
        let adapter = FlexAttachedValuesGraphqlAdapter::new(db.clone());
        // No Tenant language configuration is seeded. A canonical script/region
        // locale can author, while a non-runtime locale cannot change data.
        let mut authoring = context(tenant.id);
        authoring.locale = "sr-Latn-RS".into();
        let mut invalid = authoring.clone();
        invalid.locale = "und".into();
        assert!(matches!(
            adapter.update_values(invalid, USER_ENTITY_TYPE, user.id,
                Some(json!({"nickname": "invalid"}))).await,
            Err(AttachedValuesCommandError::Owner(error)) if error.code == "flex.attached_locale_invalid"
        ));
        let first = adapter
            .update_values(
                authoring.clone(),
                USER_ENTITY_TYPE,
                user.id,
                Some(json!({"nickname": "before", "localized_nickname": "ime"})),
            )
            .await
            .unwrap();
        assert_eq!(
            first,
            Some(json!({"nickname": "before", "localized_nickname": "ime"}))
        );
        assert_eq!(
            adapter
                .resolve_values(authoring.clone(), USER_ENTITY_TYPE, user.id, "en")
                .await
                .unwrap(),
            first
        );
        assert_eq!(
            adapter
                .resolve_values(context(tenant.id), USER_ENTITY_TYPE, user.id, "en")
                .await
                .unwrap(),
            Some(json!({"nickname": "before"}))
        );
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
                .resolve_values(authoring, USER_ENTITY_TYPE, user.id, "en")
                .await
                .unwrap(),
            first
        );
    }

    #[tokio::test]
    async fn serving_local_writes_fail_before_storage_without_authority() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(db, None, Default::default());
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
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(
            db.clone(),
            Some(registry.clone()),
            registry
                .build_runtime_extensions()
                .unwrap()
                .get::<flex_ports::FlexDonorRegistry>()
                .cloned()
                .unwrap_or_default(),
        );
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
            allowed: sea_orm::NotSet,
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
        let adapter = FlexAttachedValuesGraphqlAdapter::new_governed(
            db.clone(),
            Some(registry.clone()),
            registry
                .build_runtime_extensions()
                .unwrap()
                .get::<flex_ports::FlexDonorRegistry>()
                .cloned()
                .unwrap_or_default(),
        );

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
                allowed: sea_orm::NotSet,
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

#[cfg(feature = "mod-taxonomy")]
fn detached_category_donors() -> flex_ports::FlexDonorRegistry {
    let mut donors = flex_ports::FlexDonorRegistry::default();
    // Static declaration used only by detached category fixtures.
    donors
        .declare(flex_ports::FlexDonorDescriptor {
            owner: "taxonomy",
            entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
            resource: None,
            storage: flex_ports::FlexDonorStorage::FlexValues,
            versioned: None,
        })
        .expect("static category fixture declaration");
    donors
}
#[cfg(all(feature = "mod-accounting", feature = "mod-flex"))]
fn detached_accounting_donors() -> flex_ports::FlexDonorRegistry {
    let mut donors = flex_ports::FlexDonorRegistry::default();
    donors
        .declare(flex_ports::FlexDonorDescriptor {
            owner: "accounting",
            entity_type: ACCOUNTING_DOCUMENT_ENTITY_TYPE,
            resource: Some(rustok_api::Resource::Accounting),
            storage: flex_ports::FlexDonorStorage::OwnerAnnotations,
            versioned: None,
        })
        .expect("static accounting fixture declaration");
    donors
}

/// Host implementation of the Taxonomy-owned Category delete cleanup boundary.
///
/// Taxonomy controls the owner transaction and calls this port before deleting the Category row;
/// the host delegates only capability-owned attached rows to Flex.
#[cfg(feature = "mod-taxonomy")]
pub struct FlexTaxonomyCategoryDeleteCleanup {
    storage: SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction>,
}
#[cfg(feature = "mod-taxonomy")]
impl FlexTaxonomyCategoryDeleteCleanup {
    pub fn new(
        storage: SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction>,
    ) -> Self {
        Self { storage }
    }
    /// Explicit detached test fixture.
    pub fn detached() -> Self {
        Self::new(
            flex::in_process_registered_generic_attached_values_transaction_port(
                detached_category_donors(),
            ),
        )
    }
}
#[cfg(feature = "mod-taxonomy")]
#[async_trait::async_trait]
impl
    rustok_taxonomy_ports::TaxonomyCategoryDeleteCleanupPort<
        DatabaseTransaction,
        rustok_taxonomy::TaxonomyError,
    > for FlexTaxonomyCategoryDeleteCleanup
{
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> rustok_taxonomy::TaxonomyResult<()> {
        let scope = category_scope(tenant_id, category_id);
        self.storage
            .delete_donor_in_tx(txn, &scope)
            .await
            .and_then(|proof| proof.verify(&scope, FlexGenericWriteKind::DeleteDonor, None))
            .map_err(|error| {
                rustok_taxonomy::TaxonomyError::Database(sea_orm::DbErr::Custom(error.to_string()))
            })?;
        Ok(())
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
fn map_host_command_error(
    error: Error,
    entity_id: Uuid,
) -> flex::graphql::AttachedValuesCommandError {
    match error {
        Error::Conflict(message) => {
            rustok_api::PortError::conflict("flex.attached_revision_conflict", message).into()
        }
        Error::Forbidden(message) => {
            rustok_api::PortError::forbidden("flex.attached_scope_forbidden", message).into()
        }
        error => map_host_error_to_flex(error, entity_id).into(),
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

#[cfg(test)]
async fn load_schema<C: sea_orm::ConnectionTrait>(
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
            flex::load_generic_attached_schema(db, tenant_id, entity_type).await
        }
        #[cfg(feature = "mod-taxonomy")]
        TAXONOMY_CATEGORY_ENTITY_TYPE => {
            flex::load_generic_attached_schema(db, tenant_id, entity_type).await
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
            ("accounting.document", cfg!(feature = "mod-accounting")),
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
