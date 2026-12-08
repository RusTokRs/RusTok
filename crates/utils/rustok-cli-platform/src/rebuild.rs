//! Queued build execution command.

use std::{path::PathBuf, sync::Arc};

use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(super) async fn execute(
    db: &DatabaseConnection,
    args: &serde_json::Value,
    dry_run: bool,
) -> CliCoreResult<CommandOutcome> {
    let build_id = build_id(args)?;
    if handoff_requested(args)? {
        if dry_run {
            return Err(CliCoreError::InvalidInput {
                message: "--handoff cannot be combined with --dry-run".to_string(),
            });
        }
        let build_id = build_id.ok_or_else(|| CliCoreError::InvalidInput {
            message: "--handoff requires --build_id".to_string(),
        })?;
        let handoff = rustok_build::BuildService::new(db.clone())
            .read_candidate_handoff(build_id)
            .await
            .map_err(command_failed)?;
        return Ok(CommandOutcome::success(
            "Candidate build inputs exported; no deployment performed",
        )
        .with_data(serde_json::to_value(handoff).map_err(command_failed)?));
    }
    let executor = rustok_build::BuildExecutionService::new(
        db.clone(),
        Arc::new(rustok_build::NoopBuildEventPublisher),
        workspace_root(),
    );
    let report = match build_id {
        Some(build_id) => executor.execute_build(build_id, dry_run).await.map(Some),
        None => executor.execute_next_queued_build(dry_run).await,
    }
    .map_err(command_failed)?;

    match report {
        Some(report) => Ok(CommandOutcome::success("Build execution completed")
            .with_data(serde_json::to_value(report).map_err(command_failed)?)),
        None => Ok(CommandOutcome::success("No queued builds available")),
    }
}

fn build_id(args: &serde_json::Value) -> CliCoreResult<Option<Uuid>> {
    let options = args
        .get("options")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| CliCoreError::InvalidInput {
            message: "core rebuild expects normalized command options".to_string(),
        })?;
    options
        .get("build_id")
        .and_then(serde_json::Value::as_str)
        .map(|raw| {
            Uuid::parse_str(raw).map_err(|error| CliCoreError::InvalidInput {
                message: format!("invalid build_id '{raw}': {error}"),
            })
        })
        .transpose()
}

fn handoff_requested(args: &serde_json::Value) -> CliCoreResult<bool> {
    match args
        .get("options")
        .and_then(|options| options.get("handoff"))
    {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| CliCoreError::InvalidInput {
            message: "--handoff must be a boolean flag".to_string(),
        }),
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .and_then(|path| path.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn command_failed(error: impl std::fmt::Display) -> CliCoreError {
    CliCoreError::CommandFailed {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{build_id, handoff_requested};

    #[test]
    fn handoff_is_explicit_and_boolean() {
        assert!(!handoff_requested(&serde_json::json!({"options": {}})).unwrap());
        assert!(handoff_requested(&serde_json::json!({"options": {"handoff": true}})).unwrap());
        assert!(handoff_requested(&serde_json::json!({"options": {"handoff": "yes"}})).is_err());
    }

    #[test]
    fn parses_optional_build_id() {
        assert!(
            build_id(&serde_json::json!({ "options": {} }))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            build_id(
                &serde_json::json!({ "options": { "build_id": uuid::Uuid::nil().to_string() } })
            )
            .unwrap(),
            Some(uuid::Uuid::nil())
        );
    }
}
