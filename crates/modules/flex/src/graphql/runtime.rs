use std::sync::Arc;

use async_graphql::{Context, FieldError, Result as GraphqlResult};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError, graphql::GraphQLError};
use rustok_core::field_schema::FlexError;
use sea_orm::DatabaseConnection;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    FieldDefRegistry, FieldDefinitionCachePort, FlexAttachedFieldPolicyReadPort,
    FlexAttachedFieldReadService, FlexStandaloneService,
};

/// Host-owned attached-value operations exposed through the generic Flex GraphQL transport.
///
/// Flex owns the transport/schema contract, while the application host remains responsible for
/// validating the concrete donor identity before generic attached rows are read or written.
#[async_trait]
pub trait AttachedValuesGraphqlPort: Send + Sync {
    async fn resolve_values(
        &self,
        context: PortContext,
        entity_type: &str,
        entity_id: Uuid,
        tenant_default_locale: &str,
    ) -> std::result::Result<Option<Value>, FlexError>;

    async fn update_values(
        &self,
        context: PortContext,
        entity_type: &str,
        entity_id: Uuid,
        payload: Option<Value>,
    ) -> std::result::Result<Option<Value>, AttachedValuesCommandError>;

    async fn delete_values(
        &self,
        context: PortContext,
        entity_type: &str,
        entity_id: Uuid,
    ) -> std::result::Result<(), AttachedValuesCommandError>;
}

#[derive(Debug)]
pub enum AttachedValuesCommandError {
    Flex(FlexError),
    Owner(PortError),
}

impl std::fmt::Display for AttachedValuesCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Flex(error) => error.fmt(formatter),
            Self::Owner(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for AttachedValuesCommandError {}

impl From<FlexError> for AttachedValuesCommandError {
    fn from(error: FlexError) -> Self {
        Self::Flex(error)
    }
}

impl From<PortError> for AttachedValuesCommandError {
    fn from(error: PortError) -> Self {
        Self::Owner(error)
    }
}

pub struct FlexGraphqlRuntime {
    standalone_service: Arc<dyn FlexStandaloneService>,
    db: DatabaseConnection,
    field_registry: FieldDefRegistry,
    field_definition_cache: Arc<dyn FieldDefinitionCachePort>,
    attached_values: Arc<dyn AttachedValuesGraphqlPort>,
    attached_policy_read: FlexAttachedFieldReadService,
    definition_read: Option<flex_ports::SharedFlexDefinitionReadPort>,
    definition_create: Option<flex_ports::SharedFlexDefinitionCreatePort>,
    definition_update: Option<flex_ports::SharedFlexDefinitionUpdatePort>,
    definition_deactivate: Option<flex_ports::SharedFlexDefinitionDeactivatePort>,
    definition_reorder: Option<flex_ports::SharedFlexDefinitionReorderPort>,
}

impl FlexGraphqlRuntime {
    pub fn new(
        standalone_service: Arc<dyn FlexStandaloneService>,
        db: DatabaseConnection,
        field_registry: FieldDefRegistry,
        field_definition_cache: Arc<dyn FieldDefinitionCachePort>,
        attached_values: Arc<dyn AttachedValuesGraphqlPort>,
    ) -> Self {
        let attached_policy_read =
            FlexAttachedFieldReadService::new(db.clone(), field_registry.clone());
        let definition_read = Some(Arc::new(crate::NativeFlexDefinitionReader::new(
            field_registry.clone(),
            db.clone(),
            field_definition_cache.clone(),
        )) as flex_ports::SharedFlexDefinitionReadPort);
        let commands = Arc::new(crate::NativeFlexDefinitionCommands::new(
            db.clone(),
            field_registry.clone(),
        ));
        let definition_create =
            Some(commands.clone() as flex_ports::SharedFlexDefinitionCreatePort);
        let definition_update =
            Some(commands.clone() as flex_ports::SharedFlexDefinitionUpdatePort);
        let definition_deactivate =
            Some(commands.clone() as flex_ports::SharedFlexDefinitionDeactivatePort);
        let definition_reorder = Some(commands as flex_ports::SharedFlexDefinitionReorderPort);
        Self {
            standalone_service,
            db,
            field_registry,
            field_definition_cache,
            attached_values,
            attached_policy_read,
            definition_read,
            definition_create,
            definition_update,
            definition_deactivate,
            definition_reorder,
        }
    }

    /// Host replacement is explicit; None means no selected directory.
    pub fn with_selected_definition_read(
        mut self,
        selected: Option<flex_ports::SharedFlexDefinitionReadPort>,
    ) -> Self {
        self.definition_read = selected;
        self
    }

    pub fn with_selected_definition_create(
        mut self,
        selected: Option<flex_ports::SharedFlexDefinitionCreatePort>,
    ) -> Self {
        self.definition_create = selected;
        self
    }

    pub fn with_selected_definition_update(
        mut self,
        selected: Option<flex_ports::SharedFlexDefinitionUpdatePort>,
    ) -> Self {
        self.definition_update = selected;
        self
    }

    pub fn with_selected_definition_deactivate(
        mut self,
        selected: Option<flex_ports::SharedFlexDefinitionDeactivatePort>,
    ) -> Self {
        self.definition_deactivate = selected;
        self
    }
    pub fn with_selected_definition_reorder(
        mut self,
        selected: Option<flex_ports::SharedFlexDefinitionReorderPort>,
    ) -> Self {
        self.definition_reorder = selected;
        self
    }
    pub(crate) async fn deactivate_definition(
        &self,
        context: PortContext,
        request: flex_ports::FlexDefinitionDeactivateRequest,
    ) -> Result<flex_ports::FlexDefinitionDeactivateReceipt, PortError> {
        deactivate_selected_definition(self.definition_deactivate.as_ref(), context, request).await
    }
    pub(crate) async fn reorder_definitions(
        &self,
        context: PortContext,
        request: flex_ports::FlexDefinitionReorderRequest,
    ) -> Result<flex_ports::FlexDefinitionReorderReceipt, PortError> {
        reorder_selected_definitions(self.definition_reorder.as_ref(), context, request).await
    }

    pub(crate) async fn update_definition(
        &self,
        context: PortContext,
        request: flex_ports::FlexDefinitionUpdateRequest,
    ) -> Result<flex_ports::FlexDefinitionUpdateReceipt, PortError> {
        update_selected_definition(self.definition_update.as_ref(), context, request).await
    }

    pub(crate) async fn create_definition(
        &self,
        context: PortContext,
        request: flex_ports::FlexDefinitionCreateRequest,
    ) -> Result<flex_ports::FlexDefinitionCreateReceipt, PortError> {
        create_selected_definition(self.definition_create.as_ref(), context, request).await
    }

    pub(crate) async fn read_definitions(
        &self,
        context: PortContext,
        entity_type: &str,
        lookup: flex_ports::FlexDefinitionLookup,
    ) -> Result<Vec<flex_ports::FieldDefinitionView>, PortError> {
        read_selected_definition_directory(
            self.definition_read.as_ref(),
            context,
            entity_type,
            lookup,
        )
        .await
    }

    pub(crate) fn standalone_service(&self) -> Arc<dyn FlexStandaloneService> {
        Arc::clone(&self.standalone_service)
    }

    pub(crate) fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    pub(crate) fn field_registry(&self) -> &FieldDefRegistry {
        &self.field_registry
    }

    pub(crate) fn field_definition_cache(&self) -> &dyn FieldDefinitionCachePort {
        self.field_definition_cache.as_ref()
    }

    pub(crate) fn attached_values(&self) -> &dyn AttachedValuesGraphqlPort {
        self.attached_values.as_ref()
    }

    pub(crate) fn attached_policy_read(&self) -> &dyn FlexAttachedFieldPolicyReadPort {
        &self.attached_policy_read
    }
}

async fn create_selected_definition(
    selected: Option<&flex_ports::SharedFlexDefinitionCreatePort>,
    context: PortContext,
    request: flex_ports::FlexDefinitionCreateRequest,
) -> Result<flex_ports::FlexDefinitionCreateReceipt, PortError> {
    request.validate(&context)?;
    let creator = selected.ok_or_else(|| {
        PortError::unavailable(
            "flex.definition_create_unavailable",
            "Flex definition creator is not selected",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let receipt = tokio::time::timeout(
        deadline,
        creator.create_definition(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "flex.definition_create_timeout",
            "Flex definition creation timed out; retry the same operation",
        )
    })??;
    receipt.verify_for(&request)?;
    Ok(receipt)
}

async fn update_selected_definition(
    selected: Option<&flex_ports::SharedFlexDefinitionUpdatePort>,
    context: PortContext,
    request: flex_ports::FlexDefinitionUpdateRequest,
) -> Result<flex_ports::FlexDefinitionUpdateReceipt, PortError> {
    request.validate(&context)?;
    let updater = selected.ok_or_else(|| {
        PortError::unavailable(
            "flex.definition_update_unavailable",
            "Flex definition updater is not selected",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let receipt = tokio::time::timeout(
        deadline,
        updater.update_definition(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "flex.definition_update_timeout",
            "Flex definition update timed out; retry the same operation",
        )
    })??;
    receipt.verify_for(&request)?;
    Ok(receipt)
}

async fn deactivate_selected_definition(
    selected: Option<&flex_ports::SharedFlexDefinitionDeactivatePort>,
    context: PortContext,
    request: flex_ports::FlexDefinitionDeactivateRequest,
) -> Result<flex_ports::FlexDefinitionDeactivateReceipt, PortError> {
    request.validate(&context)?;
    let provider = selected.ok_or_else(|| {
        PortError::unavailable(
            "flex.definition_deactivate_unavailable",
            "Flex definition deactivator is not selected",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let receipt = tokio::time::timeout(
        deadline,
        provider.deactivate_definition(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "flex.definition_deactivate_timeout",
            "Flex definition deactivation timed out; retry the same operation",
        )
    })??;
    receipt.verify_for(&request)?;
    Ok(receipt)
}

async fn reorder_selected_definitions(
    selected: Option<&flex_ports::SharedFlexDefinitionReorderPort>,
    context: PortContext,
    request: flex_ports::FlexDefinitionReorderRequest,
) -> Result<flex_ports::FlexDefinitionReorderReceipt, PortError> {
    request.validate(&context)?;
    let provider = selected.ok_or_else(|| {
        PortError::unavailable(
            "flex.definition_reorder_unavailable",
            "Flex definition reorder provider is not selected",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let receipt = tokio::time::timeout(
        deadline,
        provider.reorder_definitions(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "flex.definition_reorder_timeout",
            "Flex definition reorder timed out; retry the same operation",
        )
    })??;
    receipt.verify_for(&request)?;
    Ok(receipt)
}

async fn read_selected_definition_directory(
    selected: Option<&flex_ports::SharedFlexDefinitionReadPort>,
    context: PortContext,
    entity_type: &str,
    lookup: flex_ports::FlexDefinitionLookup,
) -> Result<Vec<flex_ports::FieldDefinitionView>, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .map_err(|_| PortError::validation("flex.tenant_id_invalid", "Flex tenant is invalid"))?;
    let request = flex_ports::FlexDefinitionReadRequest {
        tenant_id,
        entity_type: entity_type.to_owned(),
        lookup,
    };
    request.validate(&context)?;
    let reader = selected.ok_or_else(|| {
        PortError::unavailable(
            "flex.definition_read_unavailable",
            "Flex definition directory is not selected",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let projection =
        tokio::time::timeout(deadline, reader.read_definitions(context, request.clone()))
            .await
            .map_err(|_| {
                PortError::timeout(
                    "flex.definition_read_timeout",
                    "Flex definition directory timed out",
                )
            })??;
    projection.verify_for(&request)?;
    Ok(projection.definitions)
}

#[cfg(test)]
mod definition_selection_tests {
    use super::*;
    use flex_ports::{
        FlexDefinitionLookup, FlexDefinitionReadPort, FlexDefinitionReadProjection,
        FlexDefinitionReadRequest, SharedFlexDefinitionReadPort,
    };
    use rustok_api::{PortActor, PortErrorKind};
    use std::time::Duration;

    #[derive(Clone, Copy)]
    enum Reply {
        Exact,
        Foreign,
        Stalled,
    }

    #[async_trait]
    impl FlexDefinitionReadPort for Reply {
        async fn read_definitions(
            &self,
            _: PortContext,
            mut request: FlexDefinitionReadRequest,
        ) -> Result<FlexDefinitionReadProjection, PortError> {
            match self {
                Reply::Exact => {}
                Reply::Foreign => request.tenant_id = Uuid::new_v4(),
                Reply::Stalled => return std::future::pending().await,
            }
            Ok(FlexDefinitionReadProjection {
                request,
                definitions: vec![],
            })
        }
    }

    #[async_trait]
    impl flex_ports::FlexDefinitionCreatePort for Reply {
        async fn create_definition(
            &self,
            _: PortContext,
            request: flex_ports::FlexDefinitionCreateRequest,
        ) -> Result<flex_ports::FlexDefinitionCreateReceipt, PortError> {
            if matches!(self, Reply::Stalled) {
                return std::future::pending().await;
            }
            let command = &request.command;
            let definition = flex_ports::FieldDefinitionView {
                id: Uuid::new_v4(),
                field_key: command.field_key.clone(),
                field_type: command.field_type.as_str().into(),
                label: serde_json::to_value(&command.label).unwrap(),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
                created_at: "2027-01-01T00:00:00Z".into(),
                updated_at: "2027-01-01T00:00:00Z".into(),
            };
            let mut receipt = flex_ports::FlexDefinitionCreateReceipt {
                request,
                definition,
                event_id: Uuid::new_v4(),
            };
            if matches!(self, Reply::Foreign) {
                receipt.request.actor_id = Uuid::new_v4();
            }
            Ok(receipt)
        }
    }

    struct UpdateReply {
        receipt: flex_ports::FlexDefinitionUpdateReceipt,
        mode: Reply,
    }

    #[async_trait]
    impl flex_ports::FlexDefinitionUpdatePort for UpdateReply {
        async fn update_definition(
            &self,
            _: PortContext,
            _: flex_ports::FlexDefinitionUpdateRequest,
        ) -> Result<flex_ports::FlexDefinitionUpdateReceipt, PortError> {
            if matches!(self.mode, Reply::Stalled) {
                return std::future::pending().await;
            }
            let mut receipt = self.receipt.clone();
            if matches!(self.mode, Reply::Foreign) {
                receipt.previous.id = Uuid::new_v4();
            }
            Ok(receipt)
        }
    }

    struct DeactivateReply {
        receipt: flex_ports::FlexDefinitionDeactivateReceipt,
        mode: Reply,
    }
    #[async_trait]
    impl flex_ports::FlexDefinitionDeactivatePort for DeactivateReply {
        async fn deactivate_definition(
            &self,
            _: PortContext,
            _: flex_ports::FlexDefinitionDeactivateRequest,
        ) -> Result<flex_ports::FlexDefinitionDeactivateReceipt, PortError> {
            if matches!(self.mode, Reply::Stalled) {
                return std::future::pending().await;
            }
            let mut receipt = self.receipt.clone();
            if matches!(self.mode, Reply::Foreign) {
                receipt.definition.is_active = true;
            }
            Ok(receipt)
        }
    }
    struct ReorderReply {
        receipt: flex_ports::FlexDefinitionReorderReceipt,
        mode: Reply,
    }
    #[async_trait]
    impl flex_ports::FlexDefinitionReorderPort for ReorderReply {
        async fn reorder_definitions(
            &self,
            _: PortContext,
            _: flex_ports::FlexDefinitionReorderRequest,
        ) -> Result<flex_ports::FlexDefinitionReorderReceipt, PortError> {
            if matches!(self.mode, Reply::Stalled) {
                return std::future::pending().await;
            }
            let mut receipt = self.receipt.clone();
            if matches!(self.mode, Reply::Foreign) {
                receipt.event_ids.clear();
            }
            Ok(receipt)
        }
    }

    #[tokio::test]
    async fn selected_deactivate_and_reorder_refuse_withdrawal_and_invalid_receipts() {
        use flex_ports::{
            FlexDefinitionDeactivateReceipt, FlexDefinitionDeactivateRequest,
            FlexDefinitionOrderItem, FlexDefinitionReorderReceipt, FlexDefinitionReorderRequest,
            SharedFlexDefinitionDeactivatePort, SharedFlexDefinitionReorderPort,
            definition_operation_id, definition_revision,
        };
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "selected-mutation",
        )
        .with_deadline(Duration::from_millis(10))
        .with_idempotency_key("selected-mutation");
        let before = flex_ports::FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: "copy".into(),
            field_type: "text".into(),
            label: serde_json::json!({"en":"Copy"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 1,
            is_active: true,
            created_at: "2027-01-01T00:00:00Z".into(),
            updated_at: "2027-01-01T00:00:00Z".into(),
        };
        let d = FlexDefinitionDeactivateRequest {
            tenant_id: tenant,
            actor_id: actor,
            entity_type: "product".into(),
            operation_id: definition_operation_id(&context).unwrap(),
            definition_id: before.id,
            expected_revision: definition_revision(&before).unwrap(),
        };
        let mut after = before.clone();
        after.is_active = false;
        after.updated_at = "2027-01-01T00:00:01Z".into();
        let receipt = FlexDefinitionDeactivateReceipt {
            request: d.clone(),
            previous: before.clone(),
            definition: after,
            event_id: Uuid::new_v4(),
        };
        let exact: SharedFlexDefinitionDeactivatePort = Arc::new(DeactivateReply {
            receipt: receipt.clone(),
            mode: Reply::Exact,
        });
        assert_eq!(
            deactivate_selected_definition(Some(&exact), context.clone(), d.clone())
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            deactivate_selected_definition(None, context.clone(), d.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable
        );
        let invalid: SharedFlexDefinitionDeactivatePort = Arc::new(DeactivateReply {
            receipt: receipt.clone(),
            mode: Reply::Foreign,
        });
        assert_eq!(
            deactivate_selected_definition(Some(&invalid), context.clone(), d.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        let stalled: SharedFlexDefinitionDeactivatePort = Arc::new(DeactivateReply {
            receipt,
            mode: Reply::Stalled,
        });
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                deactivate_selected_definition(Some(&stalled), context.clone(), d)
            )
            .await
            .unwrap()
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
        let r = FlexDefinitionReorderRequest {
            tenant_id: tenant,
            actor_id: actor,
            entity_type: "product".into(),
            operation_id: definition_operation_id(&context).unwrap(),
            items: vec![FlexDefinitionOrderItem {
                definition_id: before.id,
                expected_revision: definition_revision(&before).unwrap(),
            }],
        };
        let mut after = before.clone();
        after.position = 0;
        after.updated_at = "2027-01-01T00:00:01Z".into();
        let receipt = FlexDefinitionReorderReceipt {
            request: r.clone(),
            previous: vec![before],
            definitions: vec![after],
            event_ids: vec![Uuid::new_v4()],
        };
        let exact: SharedFlexDefinitionReorderPort = Arc::new(ReorderReply {
            receipt: receipt.clone(),
            mode: Reply::Exact,
        });
        assert_eq!(
            reorder_selected_definitions(Some(&exact), context.clone(), r.clone())
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            reorder_selected_definitions(None, context.clone(), r.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable
        );
        let invalid: SharedFlexDefinitionReorderPort = Arc::new(ReorderReply {
            receipt: receipt.clone(),
            mode: Reply::Foreign,
        });
        assert_eq!(
            reorder_selected_definitions(Some(&invalid), context.clone(), r.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        let stalled: SharedFlexDefinitionReorderPort = Arc::new(ReorderReply {
            receipt,
            mode: Reply::Stalled,
        });
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                reorder_selected_definitions(Some(&stalled), context, r)
            )
            .await
            .unwrap()
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
    }

    #[tokio::test]
    async fn selected_update_refuses_withdrawal_substituted_predecessor_and_timeout() {
        use flex_ports::{
            FlexDefinitionUpdateReceipt, FlexDefinitionUpdateRequest,
            SharedFlexDefinitionUpdatePort, UpdateFieldDefinitionCommand, definition_operation_id,
            definition_revision,
        };
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "selected-update",
        )
        .with_deadline(Duration::from_millis(10))
        .with_idempotency_key("selected-update");
        let before = flex_ports::FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: "copy".into(),
            field_type: "text".into(),
            label: serde_json::json!({"en":"Copy"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: false,
            created_at: "2027-01-01T00:00:00Z".into(),
            updated_at: "2027-01-01T00:00:00Z".into(),
        };
        let request = FlexDefinitionUpdateRequest {
            tenant_id: tenant,
            actor_id: actor,
            entity_type: "product".into(),
            operation_id: definition_operation_id(&context).unwrap(),
            definition_id: before.id,
            expected_revision: definition_revision(&before).unwrap(),
            command: UpdateFieldDefinitionCommand {
                is_active: Some(true),
                ..Default::default()
            },
        };
        let mut after = before.clone();
        after.is_active = true;
        after.updated_at = "2027-01-01T00:00:01Z".into();
        let receipt = FlexDefinitionUpdateReceipt {
            request: request.clone(),
            previous: before,
            definition: after,
            event_id: Uuid::new_v4(),
        };
        let exact: SharedFlexDefinitionUpdatePort = Arc::new(UpdateReply {
            receipt: receipt.clone(),
            mode: Reply::Exact,
        });
        assert_eq!(
            update_selected_definition(Some(&exact), context.clone(), request.clone())
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            update_selected_definition(None, context.clone(), request.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable
        );
        let foreign: SharedFlexDefinitionUpdatePort = Arc::new(UpdateReply {
            receipt: receipt.clone(),
            mode: Reply::Foreign,
        });
        assert_eq!(
            update_selected_definition(Some(&foreign), context.clone(), request.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        let stalled: SharedFlexDefinitionUpdatePort = Arc::new(UpdateReply {
            receipt,
            mode: Reply::Stalled,
        });
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                update_selected_definition(Some(&stalled), context, request)
            )
            .await
            .unwrap()
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
    }

    #[tokio::test]
    async fn selected_create_refuses_withdrawal_substituted_receipt_and_timeout() {
        use flex_ports::{
            CreateFieldDefinitionCommand, FlexDefinitionCreateRequest,
            SharedFlexDefinitionCreatePort, definition_operation_id,
        };
        use rustok_api::field_schema::FieldType;
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "selected-create",
        )
        .with_deadline(Duration::from_millis(10))
        .with_idempotency_key("selected-create");
        let request = FlexDefinitionCreateRequest {
            tenant_id: tenant,
            entity_type: "product".into(),
            actor_id: actor,
            operation_id: definition_operation_id(&context).unwrap(),
            command: CreateFieldDefinitionCommand {
                field_key: "copy".into(),
                field_type: FieldType::Text,
                label: std::collections::HashMap::from([("en".into(), "Copy".into())]),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: None,
            },
        };
        let exact: SharedFlexDefinitionCreatePort = Arc::new(Reply::Exact);
        create_selected_definition(Some(&exact), context.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(
            create_selected_definition(None, context.clone(), request.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable
        );
        let foreign: SharedFlexDefinitionCreatePort = Arc::new(Reply::Foreign);
        assert_eq!(
            create_selected_definition(Some(&foreign), context.clone(), request.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        let stalled: SharedFlexDefinitionCreatePort = Arc::new(Reply::Stalled);
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                create_selected_definition(Some(&stalled), context, request)
            )
            .await
            .unwrap()
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
    }

    #[tokio::test]
    async fn selected_directory_distinguishes_empty_withdrawal_foreign_and_stalled() {
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::system(),
            "en",
            "selected-directory",
        )
        .with_deadline(Duration::from_millis(10));
        let exact: SharedFlexDefinitionReadPort = Arc::new(Reply::Exact);
        assert!(
            read_selected_definition_directory(
                Some(&exact),
                context.clone(),
                "product",
                FlexDefinitionLookup::All
            )
            .await
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            read_selected_definition_directory(
                None,
                context.clone(),
                "product",
                FlexDefinitionLookup::All
            )
            .await
            .unwrap_err()
            .kind,
            PortErrorKind::Unavailable
        );
        let foreign: SharedFlexDefinitionReadPort = Arc::new(Reply::Foreign);
        assert_eq!(
            read_selected_definition_directory(
                Some(&foreign),
                context.clone(),
                "product",
                FlexDefinitionLookup::All
            )
            .await
            .unwrap_err()
            .kind,
            PortErrorKind::InvariantViolation
        );
        let stalled: SharedFlexDefinitionReadPort = Arc::new(Reply::Stalled);
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                read_selected_definition_directory(
                    Some(&stalled),
                    context,
                    "product",
                    FlexDefinitionLookup::All
                )
            )
            .await
            .unwrap()
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
    }
}

pub(crate) fn runtime<'ctx>(ctx: &'ctx Context<'_>) -> GraphqlResult<&'ctx FlexGraphqlRuntime> {
    ctx.data::<FlexGraphqlRuntime>().map_err(|_| {
        <FieldError as GraphQLError>::internal_error(
            "FlexGraphqlRuntime is not registered; initialize the Flex host adapter",
        )
    })
}
