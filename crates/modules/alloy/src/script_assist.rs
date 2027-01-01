//! Native implementation of the selected script assistance port.
use std::time::Duration;

use alloy_ports::{
    AlloyScriptAssistPort, SCRIPT_ASSIST_PAGE_LIMIT, ScriptAssistDetail, ScriptAssistExecution,
    ScriptAssistOutcome, ScriptAssistPage, ScriptAssistValidation, ScriptIdentity, ScriptSelector,
    ScriptSummary, script_assist_actor, source_digest,
};
use async_trait::async_trait;
use rustok_api::{Permission, PortContext, PortError};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::utils::{dynamic_to_json, json_to_dynamic};
use crate::{AlloyRuntime, ExecutionOutcome, Script, ScriptError, ScriptQuery, ScriptRegistry};

fn storage_error(error: ScriptError) -> PortError {
    match error {
        ScriptError::NotFound { .. } => {
            PortError::not_found("alloy.script_not_found", "script not found")
        }
        _ => PortError::unavailable("alloy.script_read_failed", "script lookup failed"),
    }
}

fn identity(script: &Script) -> ScriptIdentity {
    ScriptIdentity {
        tenant_id: script.tenant_id,
        id: script.id,
        name: script.name.clone(),
        revision: script.version,
    }
}

fn summary(script: &Script) -> ScriptSummary {
    ScriptSummary {
        identity: identity(script),
        status: script.status,
        description: script.description.clone(),
        updated_at: script.updated_at,
    }
}

fn deadline(context: &PortContext) -> Duration {
    Duration::from_millis(context.deadline_ms.unwrap_or(0).min(5_000))
}

async fn select_script(
    runtime: &AlloyRuntime,
    context: &PortContext,
    tenant: Uuid,
    selector: &ScriptSelector,
) -> Result<Script, PortError> {
    let storage = runtime.storage.for_tenant(tenant);
    let selection = async {
        match (&selector.id, &selector.name) {
            (Some(id), _) => storage.get(*id).await,
            (None, Some(name)) => storage.get_by_name(name).await,
            (None, None) => {
                return Err(ScriptError::NotFound {
                    name: "script selector".into(),
                });
            }
        }
    };
    let script = tokio::time::timeout(deadline(context), selection)
        .await
        .map_err(|_| {
            PortError::timeout(
                "alloy.script_lookup_deadline",
                "script lookup deadline exceeded",
            )
        })?
        .map_err(storage_error)?;
    if !identity(&script).matches_tenant(tenant) || !selector.matches(&identity(&script)) {
        return Err(PortError::conflict(
            "alloy.script_selection_mismatch",
            "selected script does not match request",
        ));
    }
    Ok(script)
}

#[async_trait]
impl AlloyScriptAssistPort for AlloyRuntime {
    async fn list_scripts(
        &self,
        context: PortContext,
        permissions: &[Permission],
    ) -> Result<ScriptAssistPage, PortError> {
        let tenant_id = script_assist_actor(&context, permissions)?;
        let storage = self.storage.for_tenant(tenant_id);
        let page = tokio::time::timeout(
            deadline(&context),
            storage.find_paginated(ScriptQuery::All, 0, SCRIPT_ASSIST_PAGE_LIMIT),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "alloy.script_lookup_deadline",
                "script lookup deadline exceeded",
            )
        })?
        .map_err(storage_error)?;
        let result = ScriptAssistPage {
            tenant_id,
            total: page.total,
            items: page.items.iter().map(summary).collect(),
        };
        if !result.matches_tenant(tenant_id) {
            return Err(PortError::invariant_violation(
                "alloy.invalid_script_page",
                "invalid script page",
            ));
        }
        Ok(result)
    }

    async fn get_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        selector: ScriptSelector,
    ) -> Result<ScriptAssistDetail, PortError> {
        let tenant = script_assist_actor(&context, permissions)?;
        let script = select_script(self, &context, tenant, &selector).await?;
        let result = ScriptAssistDetail {
            summary: summary(&script),
            workspace: script.workspace,
            trigger: script.trigger,
        };
        if !result.matches(tenant, &selector) {
            return Err(PortError::invariant_violation(
                "alloy.invalid_script_detail",
                "invalid script detail",
            ));
        }
        Ok(result)
    }

    async fn validate_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        source: String,
    ) -> Result<ScriptAssistValidation, PortError> {
        let tenant_id = script_assist_actor(&context, permissions)?;
        let source_digest = source_digest(&source)?;
        let mut scope = rhai::Scope::new();
        let (valid, message) =
            match self
                .engine
                .compile("__direct_alloy_validation__", &source, &mut scope)
            {
                Ok(_) => (true, "Script compiles successfully".to_owned()),
                Err(error) => (false, error.to_string()),
            };
        Ok(ScriptAssistValidation {
            tenant_id,
            source_digest,
            valid,
            message,
        })
    }

    async fn run_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        selector: ScriptSelector,
        params: Map<String, Value>,
    ) -> Result<ScriptAssistExecution, PortError> {
        let tenant = script_assist_actor(&context, permissions)?;
        let script = select_script(self, &context, tenant, &selector).await?;
        let script_identity = identity(&script);
        let actor_id = Uuid::parse_str(&context.actor.id)
            .map_err(|_| PortError::validation("alloy.invalid_actor", "invalid actor"))?;
        let source_digest = script.workspace.digest().map_err(|_| {
            PortError::invariant_violation("alloy.invalid_source", "invalid stored script source")
        })?;
        let scoped = self.scoped(tenant);
        // The orchestrator audits with the actual actor and runs the selected
        // immutable snapshot. Never resolve the script by name a second time.
        let result = scoped
            .orchestrator
            .run_manual_snapshot(
                &script,
                params
                    .into_iter()
                    .map(|(key, value)| (key, json_to_dynamic(value)))
                    .collect(),
                None,
                Some(context.actor.id),
            )
            .await;
        let duration_ms = result.duration_ms();
        let execution_id = result.execution_id;
        if result.script_id != script_identity.id
            || result.evidence.as_ref().is_some_and(|evidence| {
                evidence.source_revision != script_identity.revision
                    || evidence.source_digest != source_digest
            })
            || (matches!(&result.outcome, ExecutionOutcome::Success { .. })
                && result.evidence.is_none())
        {
            return Err(PortError::invariant_violation(
                "alloy.execution_identity_mismatch",
                "execution identity mismatch",
            ));
        }
        let outcome = match result.outcome {
            ExecutionOutcome::Success {
                return_value,
                entity_changes,
            } => ScriptAssistOutcome::Success {
                return_value: return_value.map(dynamic_to_json),
                changes: entity_changes
                    .into_iter()
                    .map(|(key, value)| (key, dynamic_to_json(value)))
                    .collect(),
            },
            ExecutionOutcome::Aborted { reason } => ScriptAssistOutcome::Aborted { reason },
            ExecutionOutcome::Failed { error } => ScriptAssistOutcome::Failed {
                error: error.to_string(),
            },
        };
        Ok(ScriptAssistExecution {
            script: script_identity,
            actor_id,
            execution_id,
            duration_ms,
            outcome,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RhaiWorkspace, ScriptTrigger, build_alloy_runtime, create_test_alloy_draft_runtime,
    };
    use rustok_api::PortActor;
    use sea_orm::Database;
    use sea_orm_migration::prelude::SchemaManager;

    #[tokio::test]
    async fn selected_script_assist_uses_tenant_and_exact_snapshot_with_one_actor_bound_log() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let manager = SchemaManager::new(&db);
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await.unwrap();
        }
        let runtime = build_alloy_runtime(db, create_test_alloy_draft_runtime());
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let mut script = Script::new(
            "selected",
            RhaiWorkspace::single_source("40 + 2"),
            ScriptTrigger::Manual,
        );
        script.tenant_id = tenant;
        let script = runtime.storage.save(script).await.unwrap();
        let context = |tenant: Uuid| {
            PortContext::new(
                tenant.to_string(),
                PortActor::user(actor.to_string()),
                "ru",
                "assist",
            )
            .with_deadline(Duration::from_secs(5))
        };
        let permission = [Permission::SCRIPTS_MANAGE];
        let selector = ScriptSelector::new(Some(script.id), Some(script.name.clone())).unwrap();
        let page = runtime
            .list_scripts(context(tenant), &permission)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert!(page.matches_tenant(tenant));
        assert_eq!(
            runtime
                .get_script(context(tenant), &permission, selector.clone())
                .await
                .unwrap()
                .summary
                .identity
                .id,
            script.id
        );
        assert!(
            runtime
                .get_script(context(Uuid::new_v4()), &permission, selector.clone())
                .await
                .is_err()
        );
        assert!(
            runtime
                .run_script(context(tenant), &[], selector.clone(), Map::new())
                .await
                .is_err()
        );
        let wrong = ScriptSelector::new(Some(script.id), Some("other".into())).unwrap();
        assert!(
            runtime
                .run_script(context(tenant), &permission, wrong, Map::new())
                .await
                .is_err()
        );
        assert_eq!(
            runtime
                .execution_log
                .count_for_script(script.id)
                .await
                .unwrap(),
            0
        );
        let validation = runtime
            .validate_script(context(tenant), &permission, "40 + 2".into())
            .await
            .unwrap();
        assert!(validation.valid);
        let execution = runtime
            .run_script(context(tenant), &permission, selector, Map::new())
            .await
            .unwrap();
        assert!(
            matches!(execution.outcome, ScriptAssistOutcome::Success { return_value: Some(value), .. } if value == serde_json::json!(42))
        );
        assert_eq!(execution.actor_id, actor);
        let rows = runtime
            .execution_log
            .list_for_script_for_tenant(script.id, tenant, 10)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user_id.as_deref(), Some(actor.to_string().as_str()));
        assert_eq!(rows[0].id, execution.execution_id);
    }
}
