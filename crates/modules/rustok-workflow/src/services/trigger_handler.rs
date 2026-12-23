use std::sync::Arc;

use async_trait::async_trait;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use serde_json::json;
use tracing::{error, info};

use rustok_core::events::{EventEnvelope, EventHandler, HandlerResult};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, MAX_WORKFLOW_SIGNAL_CHAIN};

use super::engine::{ScenarioAdmission, WorkflowEventOrigin};
use crate::entities::{WorkflowEntity, WorkflowStatus, workflow};
use crate::services::{WorkflowEngine, WorkflowService};

/// Subscribes to all domain events and triggers matching active workflows.
pub struct WorkflowTriggerHandler {
    db: DatabaseConnection,
    engine: Arc<WorkflowEngine>,
    service: Arc<WorkflowService>,
}

impl WorkflowTriggerHandler {
    pub fn with_extensions(mut self, extensions: &rustok_core::ModuleRuntimeExtensions) -> Self {
        self.engine = Arc::new((*self.engine).clone().with_extensions(extensions));
        self
    }

    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_event_bus(db, None)
    }

    pub(crate) fn with_event_bus(
        db: DatabaseConnection,
        events: Option<rustok_core::events::TransactionalEventBus>,
    ) -> Self {
        let engine = Arc::new(WorkflowEngine::new(db.clone()).with_event_bus(events));
        let service = Arc::new(WorkflowService::new(db.clone()));
        Self {
            db,
            engine,
            service,
        }
    }
}

#[async_trait]
impl EventHandler for WorkflowTriggerHandler {
    fn name(&self) -> &'static str {
        "WorkflowTriggerHandler"
    }

    fn handles(&self, _event: &rustok_core::events::DomainEvent) -> bool {
        // Subscribe to all events — filtering is done in handle() by matching trigger_config
        true
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        let initial_context = json!({
            "event": {
                "id": envelope.id,
                "type": envelope.event_type,
                "tenant_id": envelope.tenant_id,
                "timestamp": envelope.timestamp,
                "actor_id": envelope.actor_id,
            }
        });
        self.dispatch(
            envelope.tenant_id,
            envelope.id,
            &envelope.event_type,
            initial_context,
            WorkflowEventOrigin {
                actor_id: envelope.actor_id,
                causation_id: Some(envelope.id),
                ..Default::default()
            },
        )
        .await
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(payload, ContractEventPayload::WorkflowSignal(_))
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let payload = envelope
            .payload()
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        let ContractEventPayload::WorkflowSignal(signal) = payload else {
            return Err(rustok_core::Error::Validation(
                "Expected a Workflow signal envelope".into(),
            ));
        };
        if signal.workflow_chain.len() >= MAX_WORKFLOW_SIGNAL_CHAIN {
            return Ok(());
        }
        let selector = format!("workflow.signal.{}", signal.signal);
        self.dispatch(
            envelope.tenant_id(),
            envelope.id(),
            &selector,
            json!({"event": {
                "id": envelope.id(),
                "type": envelope.event_type(),
                "tenant_id": envelope.tenant_id(),
                "actor_id": envelope.actor_id(),
                "signal": signal.signal,
                "execution_id": signal.execution_id,
                "step_id": signal.step_id,
            }}),
            WorkflowEventOrigin {
                actor_id: envelope.actor_id(),
                causation_id: Some(envelope.id()),
                workflow_chain: signal.workflow_chain.clone(),
            },
        )
        .await
    }
}

impl WorkflowTriggerHandler {
    async fn dispatch(
        &self,
        tenant_id: uuid::Uuid,
        event_id: uuid::Uuid,
        event_type: &str,
        initial_context: serde_json::Value,
        origin: WorkflowEventOrigin,
    ) -> HandlerResult {
        let workflows = WorkflowEntity::find()
            .filter(workflow::Column::TenantId.eq(tenant_id))
            .filter(workflow::Column::Status.eq(WorkflowStatus::Active.to_string()))
            .all(&self.db)
            .await
            .map_err(|e| {
                rustok_core::Error::External(format!("DB error in WorkflowTriggerHandler: {e}"))
            })?;

        let matching: Vec<_> = workflows
            .into_iter()
            .filter(|w| {
                if origin.workflow_chain.is_empty() {
                    matches_event_trigger(&w.trigger_config, event_type)
                } else {
                    // Signal subscribers opt in by exact name. Ancestors already ran.
                    !origin.workflow_chain.contains(&w.id)
                        && w.trigger_config.get("type").and_then(|v| v.as_str()) == Some("event")
                        && w.trigger_config.get("event_type").and_then(|v| v.as_str())
                            == Some(event_type)
                }
            })
            .collect();

        if matching.is_empty()
            || !self.engine.author_enabled(tenant_id).await.map_err(|e| {
                rustok_core::Error::External(format!("Scenario admission policy failed: {e}"))
            })?
        {
            return Ok(());
        }

        info!(
            event_type = event_type,
            tenant_id = %tenant_id,
            count = matching.len(),
            "Triggering workflows for event"
        );

        // An unresolved workflow must not permanently starve other matching
        // workflows for the same source event. Attempt all owner journal writes
        // and return an error only after every match has been considered.
        let mut first_error = None;
        for workflow in matching {
            let workflow_id = workflow.id;
            let steps = match self.service.load_steps(workflow_id).await {
                Ok(steps) => steps,
                Err(error) => {
                    error!(workflow_id = %workflow_id, %error, "Workflow steps unavailable");
                    first_error.get_or_insert_with(|| {
                        rustok_core::Error::External(format!(
                            "Workflow steps for {workflow_id} could not be loaded: {error}"
                        ))
                    });
                    continue;
                }
            };
            // A source event is acknowledged only after its matching
            // executions have durable checkpoints or terminal states. Unresolved
            // receipts fail closed, while other independent workflows still
            // make progress in this same delivery attempt.
            if let Err(error) = self
                .engine
                .execute_with_origin(
                    workflow_id,
                    tenant_id,
                    Some(event_id),
                    steps,
                    initial_context.clone(),
                    origin.clone(),
                    ScenarioAdmission::selected(&workflow, false),
                )
                .await
            {
                error!(workflow_id = %workflow_id, %error, "Workflow execution not acknowledged");
                first_error.get_or_insert_with(|| {
                    rustok_core::Error::External(format!(
                        "Workflow execution for {workflow_id} was not durably confirmed: {error}"
                    ))
                });
            }
        }

        first_error.map_or(Ok(()), Err)
    }
}

fn matches_event_trigger(trigger_config: &serde_json::Value, event_type: &str) -> bool {
    let trigger_type = trigger_config.get("type").and_then(|v| v.as_str());
    if trigger_type != Some("event") {
        return false;
    }
    match trigger_config.get("event_type").and_then(|v| v.as_str()) {
        Some(pattern) => {
            if let Some(prefix) = pattern.strip_suffix('*') {
                event_type.starts_with(prefix)
            } else {
                event_type == pattern
            }
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use rustok_core::events::{DomainEvent, EventEnvelope, EventHandler};
    use sea_orm::{ActiveModelTrait, ConnectOptions, Database, EntityTrait, Set};
    use sea_orm_migration::SchemaManager;
    use uuid::Uuid;

    use crate::entities::{WorkflowStatus, workflow, workflow_execution};

    use super::WorkflowTriggerHandler;

    #[tokio::test]
    async fn duplicate_event_after_handler_restart_creates_one_execution() {
        let url = format!(
            "sqlite:file:workflow_trigger_{}?mode=memory&cache=shared",
            Uuid::new_v4()
        );
        let mut options = ConnectOptions::new(url);
        options
            .max_connections(5)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options)
            .await
            .expect("connect test database");
        let manager = SchemaManager::new(&db);
        for migration in crate::migrations::migrations() {
            migration
                .up(&manager)
                .await
                .expect("apply workflow migration");
        }

        let tenant_id = Uuid::new_v4();
        crate::scenario::enable_test_author(&db, tenant_id).await;
        let workflow_id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        workflow::ActiveModel {
            id: Set(workflow_id),
            tenant_id: Set(tenant_id),
            name: Set("Idempotent event workflow".to_string()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(serde_json::json!({
                "type": "event",
                "event_type": "product.created"
            })),
            created_by: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(&db)
        .await
        .expect("insert workflow");

        let envelope = EventEnvelope::new(
            tenant_id,
            None,
            DomainEvent::ProductCreated {
                product_id: Uuid::new_v4(),
            },
        );

        WorkflowTriggerHandler::new(db.clone())
            .with_extensions(&crate::scenario::test_extensions())
            .handle(&envelope)
            .await
            .expect("first delivery");
        wait_for_execution_count(&db, 1).await;

        // A new handler models a consumer process restarted with the same durable database.
        WorkflowTriggerHandler::new(db.clone())
            .with_extensions(&crate::scenario::test_extensions())
            .handle(&envelope)
            .await
            .expect("redelivery after restart");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let executions = workflow_execution::Entity::find()
            .all(&db)
            .await
            .expect("load executions");
        assert_eq!(executions.len(), 1);
        assert_eq!(executions[0].workflow_id, workflow_id);
        assert_eq!(executions[0].trigger_event_id, Some(envelope.id));
    }

    async fn wait_for_execution_count(db: &sea_orm::DatabaseConnection, expected: usize) {
        for _ in 0..40 {
            let count = workflow_execution::Entity::find()
                .all(db)
                .await
                .expect("load executions")
                .len();
            if count == expected {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("workflow execution count did not reach {expected}");
    }
}
