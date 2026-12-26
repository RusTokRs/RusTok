//! Executable scenario admission and per-dispatch provider policy.
use async_trait::async_trait;
use chrono::Utc;
use rustok_core::{ModuleRuntimeExtensions, events::TransactionalEventBus};
use rustok_workflow_ports::{ScenarioDraft, ScenarioPort, StepContext, StepOutput, WorkflowStep};
use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, Set, TransactionTrait};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    WorkflowError, WorkflowResult, WorkflowService,
    entities::{OnError, StepType, WorkflowActiveModel, WorkflowStatus, workflow_step},
    services::workflow_service::{validate_scenario, validate_scenario_step},
};

pub(crate) struct BoundStep {
    pub db: DatabaseConnection,
    pub policy: Option<rustok_api::module_policy::SharedModuleEffectivePolicyReader>,
    pub owner: &'static str,
    pub step: Arc<dyn WorkflowStep>,
}

#[async_trait]
impl WorkflowStep for BoundStep {
    fn step_type(&self) -> &'static str {
        self.step.step_type()
    }

    fn validate_config(&self, config: &Value) -> WorkflowResult<()> {
        self.step.validate_config(config)
    }

    async fn validate_admission(&self, config: &Value, tenant: Uuid) -> WorkflowResult<()> {
        self.require_enabled(tenant).await?;
        self.step.validate_admission(config, tenant).await
    }

    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput> {
        let tenant = context.tenant_id.ok_or_else(|| {
            WorkflowError::InvalidTriggerConfig("Missing execution tenant".into())
        })?;
        self.require_enabled(tenant).await?;
        self.step.execute(config, context).await
    }
}

impl BoundStep {
    async fn require_enabled(&self, tenant: Uuid) -> WorkflowResult<()> {
        if !crate::services::engine::modules_enabled(
            &self.db,
            self.policy.as_ref(),
            tenant,
            &["workflow", self.owner],
        )
        .await?
        {
            return Err(WorkflowError::UnknownStepType(self.step_type().into()));
        }
        Ok(())
    }
}

struct Admission {
    db: DatabaseConnection,
    service: WorkflowService,
}

pub(crate) fn bind(
    db: DatabaseConnection,
    events: Option<TransactionalEventBus>,
    extensions: &ModuleRuntimeExtensions,
) -> Arc<dyn ScenarioPort> {
    Arc::new(Admission {
        service: WorkflowService::new(db.clone())
            .with_event_bus(events)
            .with_extensions(extensions),
        db,
    })
}

#[async_trait]
impl ScenarioPort for Admission {
    async fn create_draft(
        &self,
        tenant: Uuid,
        actor: Option<Uuid>,
        draft: ScenarioDraft,
    ) -> WorkflowResult<Uuid> {
        if !self.service.engine().author_enabled(tenant).await? {
            return Err(WorkflowError::NotActive(
                "Scenario author unavailable".into(),
            ));
        }
        validate_scenario(&draft.name, &draft.trigger)?;
        if tenant.is_nil()
            || draft.name.trim().is_empty()
            || draft.name.len() > 255
            || !(1..=128).contains(&draft.steps.len())
            || !matches!(
                draft.trigger["type"].as_str(),
                Some("manual" | "cron" | "event" | "webhook")
            )
        {
            return Err(WorkflowError::InvalidTriggerConfig(
                "Invalid scenario draft".into(),
            ));
        }
        let id = Uuid::new_v4();
        let mut steps = Vec::with_capacity(draft.steps.len());
        let engine = self.service.engine();
        for (position, step) in draft.steps.into_iter().enumerate() {
            let step_type: StepType = serde_json::from_value(Value::String(step.kind.into()))
                .map_err(|_| WorkflowError::UnknownStepType(step.kind.into()))?;
            if step_type == StepType::EmitEvent {
                crate::steps::emit_event::signal_name(&step.config)?;
            }
            let row = workflow_step::Model {
                id: Uuid::new_v4(),
                workflow_id: id,
                position: position as i32,
                step_type,
                config: step.config,
                on_error: OnError::Stop,
                timeout_ms: None,
            };
            validate_scenario_step(&draft.trigger, &row)?;
            engine.validate_scenario_provider(&row)?;
            engine.validate_provider_admission(&row, tenant).await?;
            steps.push(workflow_step::ActiveModel::from(row));
        }
        let now = Utc::now().fixed_offset();
        let tx = self.db.begin().await?;
        WorkflowActiveModel {
            id: Set(id),
            tenant_id: Set(tenant),
            name: Set(draft.name),
            description: Set(Some(draft.description)),
            status: Set(WorkflowStatus::Draft),
            trigger_config: Set(draft.trigger),
            created_by: Set(actor),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(&tx)
        .await?;
        workflow_step::Entity::insert_many(steps).exec(&tx).await?;
        tx.commit().await?;
        Ok(id)
    }

    async fn receive(
        &self,
        tenant: Uuid,
        slug: &str,
        body: &[u8],
        signature: Option<&str>,
    ) -> WorkflowResult<Vec<Uuid>> {
        if !self.service.engine().author_enabled(tenant).await? {
            return Err(WorkflowError::NotActive(
                "Scenario author unavailable".into(),
            ));
        }
        self.service
            .trigger_by_webhook(tenant, slug, body, signature)
            .await
    }
}

#[cfg(test)]
pub(crate) fn test_extensions() -> ModuleRuntimeExtensions {
    struct Author;
    impl rustok_core::MigrationSource for Author {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            vec![]
        }
    }
    #[async_trait]
    impl rustok_core::RusToKModule for Author {
        fn slug(&self) -> &'static str {
            "test-author"
        }
        fn name(&self) -> &'static str {
            "Test author"
        }
        fn description(&self) -> &'static str {
            "Scenario author fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
        fn register_runtime_extensions(
            &self,
            extensions: &mut ModuleRuntimeExtensions,
        ) -> rustok_core::Result<()> {
            rustok_workflow_ports::ScenarioAuthor::register(extensions)
        }
    }
    rustok_core::ModuleRegistry::new()
        .register(Author)
        .build_runtime_extensions()
        .unwrap()
}

#[cfg(test)]
pub(crate) async fn enable_test_author(db: &DatabaseConnection, tenant: Uuid) {
    rustok_test_host::create_module_settings_schema(db)
        .await
        .unwrap();
    rustok_test_host::insert_project(db, tenant, "Workflow", "workflow", "en", None)
        .await
        .unwrap();
    enable_author_modules(db, tenant).await;
}

#[cfg(test)]
pub(crate) async fn enable_author_modules(db: &DatabaseConnection, project: Uuid) {
    for slug in ["workflow", "test-author"] {
        rustok_test_host::enable_module(db, project, slug, serde_json::json!({}))
            .await
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_workflow_ports::ScenarioStep;
    use serde_json::json;

    #[tokio::test]
    async fn scenario_commands_cannot_mint_or_replace_a_native_activity() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for m in crate::migrations::migrations() {
            m.up(&sea_orm_migration::SchemaManager::new(&db))
                .await
                .unwrap();
        }
        let tenant = Uuid::new_v4();
        enable_test_author(&db, tenant).await;
        let port = bind(db.clone(), None, &test_extensions());
        let service = WorkflowService::new(db);
        for (name, trigger, kind) in [
            ("process:forged:1", "manual", "delay"),
            ("forged", "process", "delay"),
            ("forged", "manual", "activity"),
        ] {
            assert!(
                port.create_draft(
                    tenant,
                    None,
                    ScenarioDraft {
                        name: name.to_owned(),
                        description: String::new(),
                        trigger: json!({"type":trigger}),
                        steps: vec![
                            ScenarioStep {
                                kind: "delay",
                                config: json!({"delay_ms":1})
                            },
                            ScenarioStep {
                                kind,
                                config: json!({"delay_ms":1})
                            }
                        ],
                    }
                )
                .await
                .is_err()
            );
        }
        assert!(service.list(tenant).await.unwrap().is_empty());
        let id = port
            .create_draft(
                tenant,
                None,
                ScenarioDraft {
                    name: "review".into(),
                    description: String::new(),
                    trigger: json!({"type":"manual"}),
                    steps: vec![ScenarioStep {
                        kind: "wait_for_signal",
                        config: json!({"signal":"approved"}),
                    }],
                },
            )
            .await
            .unwrap();
        let row = service.get(tenant, id).await.unwrap();
        assert_eq!(row.steps.len(), 1);
        assert!(
            service
                .update(
                    tenant,
                    id,
                    None,
                    crate::UpdateWorkflowInput {
                        trigger_config: Some(json!({"type":"process"})),
                        ..Default::default()
                    }
                )
                .await
                .is_err()
        );
        assert!(
            service
                .update_step(
                    tenant,
                    id,
                    row.steps[0].id,
                    crate::UpdateWorkflowStepInput {
                        step_type: Some(StepType::Activity),
                        position: None,
                        config: None,
                        on_error: None,
                        timeout_ms: None
                    }
                )
                .await
                .is_err()
        );
    }
}
