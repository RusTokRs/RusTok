//! # rustok-rbac-cli
//!
//! External operational command adapters for `rustok-rbac`.
//!
//! Exposes CLI commands for RBAC persistence consistency reports and system
//! role permissions repair.

use std::fs;

use rustok_cli_core::{
    CliCoreError, CliCoreResult, CommandDescriptor, CommandOutcome, CommandProvider, CommandRequest,
};
use rustok_rbac::{
    RbacSystemRoleRepairReport, apply_system_role_repair_in_transaction,
    flush_static_relation_invalidation_generation, load_consistency_stats, plan_system_role_repair,
};
use rustok_runtime::{RuntimeComposition, db_clone};
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use uuid::Uuid;

pub struct RbacCommandProvider {
    runtime: RuntimeComposition,
}

#[async_trait::async_trait]
impl CommandProvider for RbacCommandProvider {
    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor::new(
                "rbac",
                "consistency-report",
                "Report structural and semantic RBAC persistence corruption",
            ),
            CommandDescriptor::new(
                "rbac",
                "repair-system-roles",
                "Plan or apply canonical built-in role permission repair",
            )
            .with_dry_run(),
        ]
    }

    async fn execute(&self, request: CommandRequest) -> CliCoreResult<CommandOutcome> {
        match (request.namespace.as_str(), request.name.as_str()) {
            ("rbac", "consistency-report") => self.consistency_report(request.args).await,
            ("rbac", "repair-system-roles") => {
                self.repair_system_roles(request.args, request.dry_run)
                    .await
            }
            _ => Err(CliCoreError::UnknownCommand {
                namespace: request.namespace,
                name: request.name,
            }),
        }
    }
}

impl RbacCommandProvider {
    async fn consistency_report(&self, args: serde_json::Value) -> CliCoreResult<CommandOutcome> {
        let db = db_clone(self.runtime.require_host().map_err(command_failed)?);
        let stats = load_consistency_stats(&db).await.map_err(command_failed)?;
        let report = serde_json::json!({
            "users_without_roles_total": stats.users_without_roles_total,
            "orphan_user_roles_total": stats.orphan_user_roles_total,
            "orphan_role_permissions_total": stats.orphan_role_permissions_total,
            "cross_tenant_user_roles_total": stats.cross_tenant_user_roles_total,
            "cross_tenant_role_permissions_total": stats.cross_tenant_role_permissions_total,
            "reserved_role_slug_collisions_total": stats.reserved_role_slug_collisions_total,
            "system_roles_with_permission_drift_total": stats.system_roles_with_permission_drift_total,
            "missing_system_role_permissions_total": stats.missing_system_role_permissions_total,
            "extra_system_role_permissions_total": stats.extra_system_role_permissions_total,
            "invalid_static_role_permission_links_total": stats.invalid_static_role_permission_links_total,
        });
        write_output_if_requested(option_string(command_options(&args)?, "output")?, &report)?;
        Ok(CommandOutcome::success("RBAC consistency report collected").with_data(report))
    }

    async fn repair_system_roles(
        &self,
        args: serde_json::Value,
        dry_run: bool,
    ) -> CliCoreResult<CommandOutcome> {
        let options = command_options(&args)?;
        let output = option_string(options, "output")?;
        let tenant_id = option_string(options, "tenant_id")?
            .map(|raw| {
                Uuid::parse_str(raw).map_err(|_| CliCoreError::InvalidInput {
                    message: "--tenant-id must be a UUID".to_string(),
                })
            })
            .transpose()?;
        if let Some(tid) = tenant_id
            && tid.is_nil()
        {
            return Err(CliCoreError::InvalidInput {
                message: "--tenant-id must not be nil".to_string(),
            });
        }
        let apply = option_bool(options, "apply")?;
        if apply && dry_run {
            return Err(CliCoreError::InvalidInput {
                message: "--apply conflicts with --dry-run".to_string(),
            });
        }
        let all_tenants = option_bool(options, "all_tenants")?;
        if tenant_id.is_some() && all_tenants {
            return Err(CliCoreError::InvalidInput {
                message: "--tenant-id and --all-tenants are mutually exclusive".to_string(),
            });
        }
        if apply && tenant_id.is_none() && !all_tenants {
            return Err(CliCoreError::InvalidInput {
                message: "--apply requires --tenant-id or explicit --all-tenants".to_string(),
            });
        }
        let db = db_clone(self.runtime.require_host().map_err(command_failed)?);
        let (report, durable_generation) = if apply {
            apply_repair_with_generation(&db, tenant_id).await?
        } else {
            (
                plan_system_role_repair(&db, tenant_id)
                    .await
                    .map_err(command_failed)?,
                None,
            )
        };
        let changes_total = report.changes_total();
        let mut data = serde_json::to_value(&report).map_err(command_failed)?;
        let Some(object) = data.as_object_mut() else {
            return Err(command_failed(
                "RBAC repair report did not serialize as an object",
            ));
        };
        object.insert("changes_total".to_string(), changes_total.into());
        object.insert(
            "mode".to_string(),
            if apply { "apply" } else { "dry_run" }.into(),
        );
        object.insert(
            "runtime_restart_required_if_applied".to_string(),
            false.into(),
        );
        object.insert(
            "durable_generation".to_string(),
            durable_generation
                .map(serde_json::Value::from)
                .unwrap_or(serde_json::Value::Null),
        );
        object.insert(
            "scope".to_string(),
            if let Some(tenant_id) = tenant_id {
                serde_json::json!({ "tenant_id": tenant_id })
            } else {
                serde_json::json!({ "all_tenants": true })
            },
        );
        if let Err(error) = write_output_if_requested(output, &data) {
            return Err(if apply {
                command_failed(format!(
                    "RBAC repair committed, but writing the report failed; durable generation: {durable_generation:?}; {error}"
                ))
            } else {
                error
            });
        }

        let message = if apply {
            "RBAC system role repair applied with durable invalidation"
        } else {
            "RBAC system role repair plan collected"
        };
        Ok(CommandOutcome::success(message).with_data(data))
    }
}

async fn apply_repair_with_generation(
    db: &DatabaseConnection,
    tenant_id: Option<Uuid>,
) -> CliCoreResult<(RbacSystemRoleRepairReport, Option<u64>)> {
    let tx = db.begin().await.map_err(command_failed)?;
    let mut report = match apply_system_role_repair_in_transaction(&tx, tenant_id).await {
        Ok(report) => report,
        Err(error) => return Err(rollback_command_failure(tx, error).await),
    };
    // Report the generation produced by our actual static grant changes,
    // even when newly seeded roles have no users. No-op repair has no marker.
    let durable_generation =
        if report.role_permission_links_added != 0 || report.role_permission_links_removed != 0 {
            match flush_static_relation_invalidation_generation(&tx).await {
                Ok(generation) => Some(generation),
                Err(error) => return Err(rollback_command_failure(tx, error).await),
            }
        } else {
            None
        };
    tx.commit().await.map_err(|error| command_failed(format!(
        "RBAC repair commit outcome is uncertain; inspect persisted state before retrying: {error}"
    )))?;
    report.applied = true;
    report.runtime_restart_required = false;
    Ok((report, durable_generation))
}

async fn rollback_command_failure(
    tx: DatabaseTransaction,
    error: impl std::fmt::Display,
) -> CliCoreError {
    let primary = error.to_string();
    match tx.rollback().await {
        Ok(()) => command_failed(primary),
        Err(rollback_error) => {
            command_failed(format!("{primary}; rollback failed: {rollback_error}"))
        }
    }
}

pub fn command_provider(runtime: &RuntimeComposition) -> Box<dyn CommandProvider> {
    Box::new(RbacCommandProvider {
        runtime: runtime.clone(),
    })
}

fn command_options(
    args: &serde_json::Value,
) -> CliCoreResult<Option<&serde_json::Map<String, serde_json::Value>>> {
    match args.get("options") {
        None => Ok(None),
        Some(value) => value
            .as_object()
            .map(Some)
            .ok_or_else(|| CliCoreError::InvalidInput {
                message: "RBAC command options must be an object".into(),
            }),
    }
}

fn option_string<'a>(
    options: Option<&'a serde_json::Map<String, serde_json::Value>>,
    key: &str,
) -> CliCoreResult<Option<&'a str>> {
    let Some(value) = options.and_then(|options| options.get(key)) else {
        return Ok(None);
    };
    value
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(Some)
        .ok_or_else(|| CliCoreError::InvalidInput {
            message: format!("--{} must be a non-empty string", key.replace('_', "-")),
        })
}

fn option_bool(
    options: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
) -> CliCoreResult<bool> {
    let Some(value) = options.and_then(|options| options.get(key)) else {
        return Ok(false);
    };
    if let Some(value) = value.as_bool() {
        return Ok(value);
    }
    if let Some(value) = value.as_str() {
        return match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" | "" => Ok(false),
            _ => Err(CliCoreError::InvalidInput {
                message: format!("--{} must be a boolean", key.replace('_', "-")),
            }),
        };
    }
    Err(CliCoreError::InvalidInput {
        message: format!("--{} must be a boolean", key.replace('_', "-")),
    })
}

fn write_output_if_requested(path: Option<&str>, value: &serde_json::Value) -> CliCoreResult<()> {
    if let Some(path) = path {
        fs::write(
            path,
            serde_json::to_vec_pretty(value).map_err(command_failed)?,
        )
        .map_err(command_failed)?;
    }
    Ok(())
}

fn command_failed(error: impl std::fmt::Display) -> CliCoreError {
    CliCoreError::CommandFailed {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_provider_registers_expected_commands() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let commands = provider.commands();
        assert_eq!(commands.len(), 2);

        let report_cmd = commands
            .iter()
            .find(|c| c.namespace == "rbac" && c.name == "consistency-report");
        assert!(report_cmd.is_some());

        let repair_cmd = commands
            .iter()
            .find(|c| c.namespace == "rbac" && c.name == "repair-system-roles");
        assert!(repair_cmd.is_some());
    }

    fn command_request(name: &str, args: serde_json::Value) -> CommandRequest {
        CommandRequest {
            namespace: "rbac".to_string(),
            name: name.to_string(),
            args,
            dry_run: false,
        }
    }

    #[tokio::test]
    async fn repair_reports_static_generation_without_affected_users() {
        use sea_orm::{ConnectionTrait, Database};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        // Minimal owner tables and a static-grant watermark trigger. The
        // production trigger itself is covered by the RBAC migration tests.
        db.execute_unprepared(&format!(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT, slug TEXT, description TEXT, is_system BOOLEAN, UNIQUE (tenant_id, slug));
             CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT, action TEXT, description TEXT, UNIQUE (tenant_id, resource, action));
             CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL, UNIQUE (role_id, permission_id));
             CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL, role_id BLOB NOT NULL);
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO tenants VALUES (X'{tenant}');
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP);
             CREATE TRIGGER advance_grant_generation AFTER INSERT ON role_permissions
             BEGIN UPDATE rbac_invalidation_state SET generation = generation + 1 WHERE scope = 'permissions'; END;",
            tenant = tenant.simple(),
        )).await.unwrap();
        let (report, generation) = apply_repair_with_generation(&db, Some(tenant))
            .await
            .unwrap();
        assert!(report.applied);
        assert!(report.affected_users.is_empty());
        assert!(report.role_permission_links_added > 0);
        assert_eq!(generation, Some(report.role_permission_links_added));
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation.unwrap()
        );

        let (repeat, repeat_generation) = apply_repair_with_generation(&db, Some(tenant))
            .await
            .unwrap();
        assert_eq!(repeat.changes_total(), 0);
        assert_eq!(repeat_generation, None);
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation.unwrap()
        );
    }

    #[tokio::test]
    async fn unknown_command_returns_error() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let request = command_request("nonexistent-action", serde_json::json!({}));
        let result = provider.execute(request).await;
        assert!(matches!(result, Err(CliCoreError::UnknownCommand { .. })));
    }

    #[tokio::test]
    async fn repair_system_roles_rejects_mutually_exclusive_tenant_flags() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let request = command_request(
            "repair-system-roles",
            serde_json::json!({
                "options": {
                    "tenant_id": Uuid::new_v4().to_string(),
                    "all_tenants": true
                }
            }),
        );
        let result = provider.execute(request).await;
        assert!(matches!(
            result,
            Err(CliCoreError::InvalidInput { ref message }) if message.contains("mutually exclusive")
        ));
    }

    #[tokio::test]
    async fn repair_system_roles_apply_requires_tenant_or_all_tenants() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let request = command_request(
            "repair-system-roles",
            serde_json::json!({
                "options": {
                    "apply": true
                }
            }),
        );
        let result = provider.execute(request).await;
        assert!(matches!(
            result,
            Err(CliCoreError::InvalidInput { ref message }) if message.contains("--apply requires")
        ));
    }

    #[tokio::test]
    async fn repair_refuses_malformed_scope_and_conflicting_dry_run_before_connecting() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(""),
            serde_json::json!(42),
        ] {
            let request = command_request(
                "repair-system-roles",
                serde_json::json!({
                    "options": {"tenant_id": invalid, "apply": true, "all_tenants": true}
                }),
            );
            assert!(matches!(
                provider.execute(request).await,
                Err(CliCoreError::InvalidInput { .. })
            ));
        }
        let mut request = command_request(
            "repair-system-roles",
            serde_json::json!({
                "options": {"apply": true, "all_tenants": true}
            }),
        );
        request.dry_run = true;
        assert!(matches!(
            provider.execute(request).await,
            Err(CliCoreError::InvalidInput { ref message }) if message.contains("--dry-run")
        ));
    }

    #[tokio::test]
    async fn repair_system_roles_rejects_invalid_uuid() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let request = command_request(
            "repair-system-roles",
            serde_json::json!({
                "options": {
                    "tenant_id": "not-a-valid-uuid"
                }
            }),
        );
        let result = provider.execute(request).await;
        assert!(matches!(
            result,
            Err(CliCoreError::InvalidInput { ref message }) if message.contains("must be a UUID")
        ));
    }

    #[tokio::test]
    async fn repair_system_roles_rejects_nil_tenant_id() {
        let runtime = RuntimeComposition::without_database(serde_json::json!({}));
        let provider = command_provider(&runtime);
        let request = command_request(
            "repair-system-roles",
            serde_json::json!({
                "options": {
                    "tenant_id": Uuid::nil().to_string()
                }
            }),
        );
        let result = provider.execute(request).await;
        assert!(matches!(
            result,
            Err(CliCoreError::InvalidInput { ref message }) if message.contains("must not be nil")
        ));
    }
}

#[cfg(test)]
mod contract_tests;
