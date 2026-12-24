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
#[cfg(feature = "mod-accounting")]
use flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE;
use flex::GenericAttachedFieldDefinitionService;
#[cfg(feature = "mod-taxonomy")]
use flex::TAXONOMY_CATEGORY_ENTITY_TYPE;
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
    flex_ports::FlexGenericDonors,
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
        let owner = flex::entity_type::attached_donor_module_slug(entity_type)
            .or_else(|| self.1.get(entity_type).map(|donor| donor.owner))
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

            async fn reorder(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                ids: &[Uuid],
            ) -> Result<Vec<FieldDefinitionView>, FlexError> {
                let rows =
                    <$service>::reorder_with_admission(db, tenant_id, ids, self.1.as_ref()).await?;
                Ok(rows
                    .into_iter()
                    .map(field_definition_model_to_view)
                    .collect())
            }

            async fn create(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                input: CreateFieldDefinitionCommand,
            ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
                let (row, event) = <$service>::create_with_admission(
                    db,
                    &self.0,
                    tenant_id,
                    actor_id,
                    input,
                    self.1.as_ref(),
                )
                .await?;
                Ok((field_definition_model_to_view(row), event))
            }

            async fn update(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
                input: UpdateFieldDefinitionCommand,
            ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
                let (row, event) = <$service>::update_with_admission(
                    db,
                    &self.0,
                    tenant_id,
                    actor_id,
                    id,
                    input,
                    self.1.as_ref(),
                )
                .await?;
                Ok((field_definition_model_to_view(row), event))
            }

            async fn deactivate(
                &self,
                db: &DatabaseConnection,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
            ) -> Result<EventEnvelope, FlexError> {
                <$service>::deactivate_with_admission(
                    db,
                    &self.0,
                    tenant_id,
                    actor_id,
                    id,
                    self.1.as_ref(),
                )
                .await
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

/// Detached registry for isolated persistence/read adapters.
pub fn build_field_def_registry(
    events: &TransactionalEventBus,
) -> rustok_core::Result<FieldDefRegistry> {
    build_registry_with_admission(
        events,
        Arc::new(DetachedFieldDefinitionWriteAdmission),
        None,
        &Default::default(),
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
        &Default::default(),
    )
}

#[cfg(any(feature = "mod-flex", test))]
pub(crate) fn build_governed_field_def_registry(
    events: &TransactionalEventBus,
    registry: Option<rustok_core::ModuleRegistry>,
    donors: Option<flex_ports::FlexGenericDonors>,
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
    donors: &flex_ports::FlexGenericDonors,
) -> rustok_core::Result<FieldDefRegistry> {
    let selected = |slug: &str| selection.is_none_or(|registry| registry.contains(slug));
    let mut registry = FieldDefRegistry::new();
    if selected("auth") {
        registry.register(Arc::new(UserFieldDefinitionService(
            events.clone(),
            admission.clone(),
        )))?;
    }
    // Historical definition tables are not proof that their owners are selected.
    if cfg!(feature = "mod-order") && selected("order") {
        registry.register(Arc::new(OrderFieldDefinitionService(
            events.clone(),
            admission.clone(),
        )))?;
    }
    if cfg!(feature = "mod-product") && selected("product") {
        registry.register(Arc::new(ProductFieldDefinitionService(
            events.clone(),
            admission.clone(),
        )))?;
    }
    if cfg!(feature = "mod-forum") && selected("forum") {
        registry.register(Arc::new(TopicFieldDefinitionService(
            events.clone(),
            admission.clone(),
        )))?;
    }
    #[cfg(feature = "mod-accounting")]
    if selected("accounting") {
        registry.register(Arc::new(
            GenericAttachedFieldDefinitionService::new(
                ACCOUNTING_DOCUMENT_ENTITY_TYPE,
                Arc::new(events.clone()),
            )
            .with_write_admission(admission.clone()),
        ))?;
    }
    #[cfg(feature = "mod-taxonomy")]
    if selected("taxonomy") {
        registry.register(Arc::new(
            GenericAttachedFieldDefinitionService::new(
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                Arc::new(events.clone()),
            )
            .with_write_admission(admission.clone()),
        ))?;
    }
    if let Some(selection) = selection {
        for descriptor in donors.iter() {
            if !selection.contains(descriptor.owner) {
                return Err(rustok_core::Error::Validation(
                    "Unselected Flex donor owner".into(),
                ));
            }
            registry.register_generic(
                descriptor,
                Arc::new(
                    GenericAttachedFieldDefinitionService::new(
                        descriptor.entity_type,
                        Arc::new(events.clone()),
                    )
                    .with_write_admission(admission.clone()),
                ),
            )?;
        }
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

    #[tokio::test]
    async fn governed_registry_denies_every_definition_write_without_authority() {
        use flex::CreateFieldDefinitionCommand;
        use rustok_core::field_schema::FieldType;

        let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let registry = super::build_registry_with_admission(
            &events,
            Arc::new(super::ServerFieldDefinitionWriteAdmission(
                None,
                Default::default(),
            )),
            None,
            &Default::default(),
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
            flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE,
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
        let governed =
            super::build_governed_field_def_registry(&events, Some(selected.clone()), None)
                .unwrap();
        let read = super::build_selected_field_def_registry(&events, &selected).unwrap();
        for donor in [
            "user",
            "product",
            "order",
            "topic",
            "taxonomy.category",
            flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE,
        ] {
            assert!(missing.get(donor).is_err(), "{donor} without authority");
            assert_eq!(governed.get(donor).is_ok(), donor == "user", "{donor}");
            assert_eq!(read.get(donor).is_ok(), donor == "user", "{donor} read");
        }
        #[cfg(feature = "mod-taxonomy")]
        {
            let selected = selected.register(rustok_taxonomy::TaxonomyModule);
            let governed =
                super::build_governed_field_def_registry(&events, Some(selected), None).unwrap();
            assert!(governed.get(flex::TAXONOMY_CATEGORY_ENTITY_TYPE).is_ok());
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
            (
                flex::ACCOUNTING_DOCUMENT_ENTITY_TYPE,
                cfg!(feature = "mod-accounting"),
            ),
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
            .get(flex::TAXONOMY_CATEGORY_ENTITY_TYPE)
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
