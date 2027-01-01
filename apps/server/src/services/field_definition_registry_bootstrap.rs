//! Server-side registration of field-definition services.
//! This file wires concrete module implementations into generic registry.

use std::sync::Arc;

use async_trait::async_trait;
use sea_orm::DatabaseConnection;
#[cfg(any(feature = "mod-flex", test))]
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

use rustok_core::field_schema::FlexError;
use rustok_events::EventEnvelope;

use crate::models::order_field_definitions::Model as OrderModel;
use crate::models::product_field_definitions::Model as ProductModel;
use crate::models::topic_field_definitions::Model as TopicModel;
use crate::models::user_field_definitions::Model as UserModel;
use crate::services::order_field_service::OrderFieldService;
use crate::services::product_field_service::ProductFieldService;
use crate::services::topic_field_service::TopicFieldService;
use crate::services::user_field_service::UserFieldService;
use flex::GenericAttachedFieldDefinitionService;
use flex::{
    CreateFieldDefinitionCommand, FieldDefRegistry, FieldDefinitionService, FieldDefinitionView,
    FieldDefinitionViewSource, UpdateFieldDefinitionCommand,
};
use rustok_core::events::TransactionalEventBus;

use flex::registry::{DetachedFieldDefinitionWriteAdmission, FieldDefinitionWriteAdmission};

struct UserFieldDefinitionService(
    TransactionalEventBus,
    Arc<dyn FieldDefinitionWriteAdmission>,
);
struct OrderFieldDefinitionService(
    TransactionalEventBus,
    Arc<dyn FieldDefinitionWriteAdmission>,
);
struct ProductFieldDefinitionService(
    TransactionalEventBus,
    Arc<dyn FieldDefinitionWriteAdmission>,
);
struct TopicFieldDefinitionService(
    TransactionalEventBus,
    Arc<dyn FieldDefinitionWriteAdmission>,
);

#[cfg(any(feature = "mod-flex", test))]
struct ServerFieldDefinitionWriteAdmission(
    Option<rustok_core::ModuleRegistry>,
    flex_ports::FlexDonorRegistry,
);

#[cfg(any(feature = "mod-flex", test))]
#[async_trait]
impl FieldDefinitionWriteAdmission for ServerFieldDefinitionWriteAdmission {
    async fn begin(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<DatabaseTransaction, FlexError> {
        let registry = self.0.as_ref().ok_or_else(|| {
            FlexError::Database("Flex definition write authority is unavailable".into())
        })?;
        let owner = self
            .1
            .get(entity_type)
            .map(|donor| donor.owner)
            .ok_or_else(|| FlexError::UnknownEntityType(entity_type.to_string()))?;
        super::effective_module_policy::begin_governed_flex_write(
            db,
            registry,
            tenant_id,
            Some(owner),
            true,
        )
        .await
    }
}

macro_rules! impl_field_definition_view_source {
    ($model:ty) => {
        impl FieldDefinitionViewSource for $model {
            fn id(&self) -> Uuid {
                self.id
            }
            fn field_key(&self) -> &str {
                &self.field_key
            }
            fn field_type(&self) -> &str {
                &self.field_type
            }
            fn label(&self) -> &serde_json::Value {
                &self.label
            }
            fn description(&self) -> Option<&serde_json::Value> {
                self.description.as_ref()
            }
            fn is_localized(&self) -> bool {
                self.is_localized
            }
            fn is_required(&self) -> bool {
                self.is_required
            }
            fn default_value(&self) -> Option<&serde_json::Value> {
                self.default_value.as_ref()
            }
            fn validation(&self) -> Option<&serde_json::Value> {
                self.validation.as_ref()
            }
            fn position(&self) -> i32 {
                self.position
            }
            fn is_active(&self) -> bool {
                self.is_active
            }
            fn created_at(&self) -> String {
                self.created_at.to_rfc3339()
            }
            fn updated_at(&self) -> String {
                self.updated_at.to_rfc3339()
            }
        }
    };
}

impl_field_definition_view_source!(UserModel);
impl_field_definition_view_source!(OrderModel);
impl_field_definition_view_source!(ProductModel);
impl_field_definition_view_source!(TopicModel);

fn field_definition_model_to_view<T: FieldDefinitionViewSource>(model: T) -> FieldDefinitionView {
    FieldDefinitionView::from_source(&model)
}

macro_rules! impl_field_definition_service_adapter {
    ($adapter:ty, $entity_type:literal, $service:ty) => {
        #[async_trait]
        impl FieldDefinitionService for $adapter {
            fn entity_type(&self) -> &'static str {
                $entity_type
            }

            async fn list_all(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
            ) -> Result<Vec<FieldDefinitionView>, FlexError> {
                let rows = <$service>::list_all(db, tenant_id).await?;
                Ok(rows
                    .into_iter()
                    .map(field_definition_model_to_view)
                    .collect())
            }

            async fn list_active(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
            ) -> Result<Vec<FieldDefinitionView>, FlexError> {
                let rows = <$service>::list_active(db, tenant_id).await?;
                Ok(rows
                    .into_iter()
                    .map(field_definition_model_to_view)
                    .collect())
            }

            async fn find_by_id(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                id: Uuid,
            ) -> Result<Option<FieldDefinitionView>, FlexError> {
                let row = <$service>::find_by_id(db, tenant_id, id).await?;
                Ok(row.map(field_definition_model_to_view))
            }

            async fn list_for_update_in_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
            ) -> Result<Vec<FieldDefinitionView>, FlexError> {
                <$service>::list_for_update_in_tx(txn, tenant_id)
                    .await
                    .map(|rows| {
                        rows.into_iter()
                            .map(field_definition_model_to_view)
                            .collect()
                    })
            }

            async fn reorder_in_admitted_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                ids: &[Uuid],
            ) -> Result<(Vec<FieldDefinitionView>, Vec<EventEnvelope>), FlexError> {
                let (rows, events) =
                    <$service>::reorder_in_admitted_tx(txn, &self.0, tenant_id, actor_id, ids)
                        .await?;
                Ok((
                    rows.into_iter()
                        .map(field_definition_model_to_view)
                        .collect(),
                    events,
                ))
            }

            async fn begin_create(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                input: &CreateFieldDefinitionCommand,
            ) -> Result<sea_orm::DatabaseTransaction, FlexError> {
                <$service>::begin_create_with_admission(db, tenant_id, input, self.1.as_ref()).await
            }

            async fn create_in_admitted_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                input: CreateFieldDefinitionCommand,
            ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
                let (row, event) =
                    <$service>::create_in_admitted_tx(txn, &self.0, tenant_id, actor_id, input)
                        .await?;
                Ok((field_definition_model_to_view(row), event))
            }

            async fn begin_definition_write(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
            ) -> Result<sea_orm::DatabaseTransaction, FlexError> {
                <$service>::begin_definition_write_with_admission(db, tenant_id, self.1.as_ref())
                    .await
            }

            async fn read_for_update_in_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
                id: Uuid,
            ) -> Result<Option<FieldDefinitionView>, FlexError> {
                <$service>::read_for_update_in_tx(txn, tenant_id, id)
                    .await
                    .map(|row| row.map(field_definition_model_to_view))
            }

            async fn update_in_admitted_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
                input: UpdateFieldDefinitionCommand,
            ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
                let (row, event) =
                    <$service>::update_in_admitted_tx(txn, &self.0, tenant_id, actor_id, id, input)
                        .await?;
                Ok((field_definition_model_to_view(row), event))
            }

            async fn deactivate_in_admitted_tx(
                &self,
                txn: &sea_orm::DatabaseTransaction,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
            ) -> Result<EventEnvelope, FlexError> {
                <$service>::deactivate_in_admitted_tx(txn, &self.0, tenant_id, actor_id, id).await
            }
        }
    };
}

impl_field_definition_service_adapter!(UserFieldDefinitionService, "user", UserFieldService);
impl_field_definition_service_adapter!(OrderFieldDefinitionService, "order", OrderFieldService);
impl_field_definition_service_adapter!(
    ProductFieldDefinitionService,
    "product",
    ProductFieldService
);
impl_field_definition_service_adapter!(TopicFieldDefinitionService, "topic", TopicFieldService);

fn declared_donors(
    registry: &rustok_core::ModuleRegistry,
) -> rustok_core::Result<flex_ports::FlexDonorRegistry> {
    Ok(registry
        .build_runtime_extensions()?
        .get::<flex_ports::FlexDonorRegistry>()
        .cloned()
        .unwrap_or_default())
}

fn detached_donor_registry() -> rustok_core::ModuleRegistry {
    let registry = rustok_core::ModuleRegistry::new().register(rustok_auth::AuthModule);
    #[cfg(feature = "mod-order")]
    let registry = registry.register(rustok_order::OrderModule);
    #[cfg(feature = "mod-product")]
    let registry = registry.register(rustok_product::ProductModule);
    #[cfg(feature = "mod-forum")]
    let registry = registry.register(rustok_forum::ForumModule);
    #[cfg(feature = "mod-accounting")]
    let registry = registry.register(rustok_accounting::AccountingModule);
    #[cfg(feature = "mod-taxonomy")]
    let registry = registry.register(rustok_taxonomy::TaxonomyModule);
    registry
}

/// Detached registry for isolated persistence/read adapters.
pub fn build_field_def_registry(
    events: &TransactionalEventBus,
) -> rustok_core::Result<FieldDefRegistry> {
    let selected = detached_donor_registry();
    build_registry_with_admission(
        events,
        Arc::new(DetachedFieldDefinitionWriteAdmission),
        Some(&selected),
        &declared_donors(&selected)?,
    )
}

/// Read-only owner composition for module consumers such as Product catalog.
/// A compiled crate alone is not a selected donor.
#[cfg(any(feature = "mod-product", test))]
pub(crate) fn build_selected_field_def_registry(
    events: &TransactionalEventBus,
    registry: &rustok_core::ModuleRegistry,
) -> rustok_core::Result<FieldDefRegistry> {
    build_registry_with_admission(
        events,
        Arc::new(DetachedFieldDefinitionWriteAdmission),
        Some(registry),
        &declared_donors(registry)?,
    )
}

/// The host selects one schema reader for Product's public projections.
/// The historical definition tables remain readable in native Product profiles
/// even without the optional Flex administration module (MP-05).
#[cfg(feature = "mod-product")]
pub(crate) type SelectedProductFlexSchema = Arc<dyn flex_ports::FlexAttachedSchemaReadPort>;

#[cfg(feature = "mod-product")]
pub(crate) fn select_product_flex_schema(
    server: &crate::services::server_runtime_context::ServerRuntimeContext,
    events: &TransactionalEventBus,
    registry: Option<&rustok_core::ModuleRegistry>,
    local: Option<Option<SelectedProductFlexSchema>>,
) -> rustok_core::Result<Option<SelectedProductFlexSchema>> {
    // An explicit None masks any stale reader. A disabled donor is never
    // resurrected by an override or by a compiled native adapter.
    if registry.is_some_and(|registry| !registry.contains("product")) {
        return Ok(None);
    }
    if let Some(selected) = local {
        server.shared_insert(selected.clone());
        return Ok(selected);
    }
    if let Some(selected) = server.shared_get::<Option<SelectedProductFlexSchema>>() {
        return Ok(selected);
    }
    let selected = if let Some(port) = server.shared_get::<SelectedProductFlexSchema>() {
        Some(port)
    } else {
        let definitions = match registry {
            Some(registry) => build_selected_field_def_registry(events, registry)?,
            None => build_field_def_registry(events)?,
        };
        Some(Arc::new(flex::FlexAttachedFieldReadService::new(
            server.db_clone(),
            definitions,
        )) as SelectedProductFlexSchema)
    };
    // Two default composition callers must receive the same selection.
    Ok(server.shared_get_or_insert(selected))
}

#[cfg(any(feature = "mod-flex", test))]
pub(crate) fn build_governed_field_def_registry(
    events: &TransactionalEventBus,
    registry: Option<rustok_core::ModuleRegistry>,
    donors: Option<flex_ports::FlexDonorRegistry>,
) -> rustok_core::Result<FieldDefRegistry> {
    let Some(registry) = registry else {
        // Missing serving authority must not expose even read-only adapters.
        return Ok(FieldDefRegistry::new());
    };
    let donors = if registry.contains("flex") {
        donors.unwrap_or_default()
    } else {
        Default::default()
    };
    build_registry_with_admission(
        events,
        Arc::new(ServerFieldDefinitionWriteAdmission(
            Some(registry.clone()),
            donors.clone(),
        )),
        Some(&registry),
        &donors,
    )
}

fn build_registry_with_admission(
    events: &TransactionalEventBus,
    admission: Arc<dyn FieldDefinitionWriteAdmission>,
    selection: Option<&rustok_core::ModuleRegistry>,
    donors: &flex_ports::FlexDonorRegistry,
) -> rustok_core::Result<FieldDefRegistry> {
    let mut registry = FieldDefRegistry::new();
    for descriptor in donors.iter() {
        if !selection.is_some_and(|selection| selection.contains(descriptor.owner)) {
            return Err(rustok_core::Error::Validation(
                "Unselected Flex donor owner".into(),
            ));
        }
        let service: Arc<dyn FieldDefinitionService> =
            match descriptor.storage {
                flex_ports::FlexDonorStorage::OwnerValues
                | flex_ports::FlexDonorStorage::OwnerLocal => match descriptor.entity_type {
                    "user" => Arc::new(UserFieldDefinitionService(
                        events.clone(),
                        admission.clone(),
                    )),
                    "order" if cfg!(feature = "mod-order") => Arc::new(
                        OrderFieldDefinitionService(events.clone(), admission.clone()),
                    ),
                    "product" if cfg!(feature = "mod-product") => Arc::new(
                        ProductFieldDefinitionService(events.clone(), admission.clone()),
                    ),
                    "topic" if cfg!(feature = "mod-forum") => Arc::new(
                        TopicFieldDefinitionService(events.clone(), admission.clone()),
                    ),
                    _ => {
                        return Err(rustok_core::Error::Validation(
                            "No owner definition adapter for historical storage".into(),
                        ));
                    }
                },
                flex_ports::FlexDonorStorage::FlexValues
                | flex_ports::FlexDonorStorage::OwnerAnnotations => Arc::new(
                    GenericAttachedFieldDefinitionService::for_declared_donor(
                        &descriptor,
                        Arc::new(events.clone()),
                    )
                    .with_write_admission(admission.clone()),
                ),
            };
        registry.register_declared(descriptor, service)?;
    }
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rustok_core::events::{MemoryTransport, TransactionalEventBus};
    use rustok_core::field_schema::FlexError;

    use super::build_field_def_registry;

    fn registry() -> flex::FieldDefRegistry {
        let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        build_field_def_registry(&events).unwrap()
    }

    #[cfg(feature = "mod-product")]
    #[tokio::test]
    async fn product_schema_selection_reuses_exact_authority_and_masks_stale_reader() {
        use super::{SelectedProductFlexSchema, select_product_flex_schema};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), Default::default());
        let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let registry = super::detached_donor_registry();
        let selected: SelectedProductFlexSchema = Arc::new(
            flex::FlexAttachedFieldReadService::new(db, flex::FieldDefRegistry::new()),
        );
        let first = select_product_flex_schema(
            &server,
            &events,
            Some(&registry),
            Some(Some(selected.clone())),
        )
        .unwrap()
        .unwrap();
        let second = select_product_flex_schema(&server, &events, Some(&registry), None)
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&selected, &first));
        assert!(Arc::ptr_eq(&first, &second));
        let runtime = rustok_product::ProductCatalogReadRuntime::in_process_with_flex_schema(
            server.db_clone(),
            events.clone(),
            None,
            None,
            None,
            Some(first.clone()),
        );
        assert!(runtime.matches_selected_flex_schema(&Some(first.clone())));
        assert!(!runtime.matches_selected_flex_schema(&None));
        assert!(!runtime.matches_selected_flex_schema(&Some(Arc::new(
            flex::FlexAttachedFieldReadService::new(
                server.db_clone(),
                flex::FieldDefRegistry::new()
            ),
        ))));
        server.shared_insert(selected.clone());
        assert!(
            select_product_flex_schema(&server, &events, Some(&registry), Some(None),)
                .unwrap()
                .is_none()
        );
        assert!(
            select_product_flex_schema(&server, &events, Some(&registry), None,)
                .unwrap()
                .is_none()
        );
        assert!(
            select_product_flex_schema(
                &server,
                &events,
                Some(&rustok_core::ModuleRegistry::new()),
                Some(Some(selected)),
            )
            .unwrap()
            .is_none()
        );
    }

    #[tokio::test]
    async fn governed_registry_denies_every_definition_write_without_authority() {
        use flex::CreateFieldDefinitionCommand;
        use rustok_core::field_schema::FieldType;

        let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let selected = super::detached_donor_registry();
        let donors = super::declared_donors(&selected).unwrap();
        let registry = super::build_registry_with_admission(
            &events,
            Arc::new(super::ServerFieldDefinitionWriteAdmission(
                None,
                donors.clone(),
            )),
            Some(&selected),
            &donors,
        )
        .unwrap();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant_id = uuid::Uuid::new_v4();
        let id = uuid::Uuid::new_v4();
        // No donor tables: every mutation must fail at the authority boundary.
        for donor in [
            "user",
            "product",
            "order",
            "topic",
            "taxonomy.category",
            "accounting.document",
        ] {
            let Ok(service) = registry.get(donor) else {
                continue;
            };
            let create = service
                .create(
                    &db,
                    tenant_id,
                    None,
                    CreateFieldDefinitionCommand {
                        field_key: "test".into(),
                        field_type: FieldType::Text,
                        label: std::collections::HashMap::from([("en".into(), "Test".into())]),
                        description: None,
                        is_localized: false,
                        is_required: false,
                        default_value: None,
                        validation: None,
                        position: None,
                    },
                )
                .await;
            let update = service
                .update(
                    &db,
                    tenant_id,
                    None,
                    id,
                    flex::UpdateFieldDefinitionCommand {
                        label: None,
                        description: None,
                        is_localized: None,
                        is_required: None,
                        default_value: None,
                        validation: None,
                        position: None,
                        is_active: Some(false),
                        verify_existing_values: false,
                    },
                )
                .await;
            let deactivate = service.deactivate(&db, tenant_id, None, id).await;
            let reorder = service.reorder(&db, tenant_id, &[id]).await;
            for error in [create.err(), update.err(), deactivate.err(), reorder.err()] {
                assert!(
                    matches!(error, Some(FlexError::Database(message))
                    if message == "Flex definition write authority is unavailable"),
                    "{donor}"
                );
            }
        }
    }

    #[test]
    fn governed_registry_exposes_only_selected_donors_or_none_without_authority() {
        let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let missing = super::build_governed_field_def_registry(&events, None, None).unwrap();
        let selected = rustok_core::ModuleRegistry::new().register(rustok_auth::AuthModule);
        let declarations = super::declared_donors(&selected).unwrap();
        let governed = super::build_governed_field_def_registry(
            &events,
            Some(selected.clone()),
            Some(declarations),
        )
        .unwrap();
        assert!(missing.get("user").is_err());
        assert!(governed.get("user").is_err(), "Flex is not selected");
        let read = super::build_selected_field_def_registry(&events, &selected).unwrap();
        assert!(read.get("user").is_ok());
        #[cfg(feature = "mod-flex")]
        {
            let selected = selected.register(flex::FlexModule);
            let donors = super::declared_donors(&selected).unwrap();
            let governed =
                super::build_governed_field_def_registry(&events, Some(selected), Some(donors))
                    .unwrap();
            assert!(governed.get("user").is_ok());
            assert!(governed.get("topic").is_err());
        }
    }

    #[test]
    fn registry_bootstrap_matches_selected_donor_owners() {
        let registry = registry();
        for (entity_type, selected) in [
            ("user", true),
            ("order", cfg!(feature = "mod-order")),
            ("product", cfg!(feature = "mod-product")),
            ("topic", cfg!(feature = "mod-forum")),
            ("taxonomy.category", cfg!(feature = "mod-taxonomy")),
            ("accounting.document", cfg!(feature = "mod-accounting")),
        ] {
            match registry.get(entity_type) {
                Ok(service) => {
                    assert!(selected, "unselected donor {entity_type} was registered");
                    assert_eq!(service.entity_type(), entity_type);
                }
                Err(error) => {
                    assert!(!selected, "selected donor {entity_type} was omitted");
                    assert!(
                        matches!(error, FlexError::UnknownEntityType(name) if name == entity_type)
                    );
                }
            }
        }
    }

    #[cfg(feature = "mod-taxonomy")]
    #[test]
    fn registry_bootstrap_registers_taxonomy_category_reference_donor() {
        let registry = registry();
        let category_service = registry
            .get("taxonomy.category")
            .expect("taxonomy.category donor should be registered when Taxonomy is compiled");
        assert_eq!(category_service.entity_type(), "taxonomy.category");
    }

    #[test]
    fn registry_bootstrap_keeps_unknown_entity_type_error() {
        let registry = registry();
        let err = match registry.get("unknown") {
            Ok(_) => panic!("unknown entity type should return error"),
            Err(err) => err,
        };
        assert!(matches!(err, FlexError::UnknownEntityType(_)));
    }
}
