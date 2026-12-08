//! Queued build execution command.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(super) async fn execute(
    db: &DatabaseConnection,
    args: &serde_json::Value,
    dry_run: bool,
) -> CliCoreResult<CommandOutcome> {
    validate_rebuild_args(args)?;
    let build_id = build_id(args)?;
    let handoff = handoff_requested(args)?;
    let release_input = release_input_path(args)?;
    if let Some(overlay) = release_overlay_options(args)? {
        if dry_run || handoff {
            return Err(CliCoreError::InvalidInput {
                message: "--release-overlay-cas cannot be combined with --dry-run or --handoff"
                    .to_string(),
            });
        }
        if overlay.overlay_digest.is_some() != release_input.is_some() {
            return Err(CliCoreError::InvalidInput {
                message: "Reading a CAS overlay requires both --release-overlay-digest and --release-input".to_string(),
            });
        }
        let build_id = build_id.ok_or_else(|| CliCoreError::InvalidInput {
            message: "--release-overlay-cas requires --build-id".to_string(),
        })?;
        let input = rustok_build::BuildService::new(db.clone())
            .read_candidate_release_input(build_id)
            .await
            .map_err(command_failed)?;
        if let (Some(digest), Some(destination)) = (overlay.overlay_digest, release_input) {
            let path = destination.clone();
            let verified_input = input.clone();
            tokio::task::spawn_blocking(move || {
                let bytes = verified_input
                    .read_native_candidate_overlay(
                        &overlay.cas_root,
                        &overlay.platform_source_digest,
                        &digest,
                    )
                    .map_err(command_failed)?;
                write_release_input(&path, &bytes).map_err(command_failed)
            })
            .await
            .map_err(command_failed)??;
            return Ok(release_input_outcome(&destination, &input));
        }
        let receipt = tokio::task::spawn_blocking(move || {
            input.publish_native_candidate_overlay(
                &overlay.cas_root,
                &overlay.platform_source_digest,
            )
        })
        .await
        .map_err(command_failed)?
        .map_err(command_failed)?;
        return Ok(CommandOutcome::success(
            "Candidate overlay published to source CAS; no build, release, or activation performed",
        )
        .with_data(serde_json::to_value(receipt).map_err(command_failed)?));
    }
    if let Some(destination) = release_input {
        if dry_run || handoff {
            return Err(CliCoreError::InvalidInput {
                message: "--release-input cannot be combined with --dry-run or --handoff"
                    .to_string(),
            });
        }
        let build_id = build_id.ok_or_else(|| CliCoreError::InvalidInput {
            message: "--release-input requires --build_id".to_string(),
        })?;
        let input = rustok_build::BuildService::new(db.clone())
            .read_candidate_release_input(build_id)
            .await
            .map_err(command_failed)?;
        write_release_input(&destination, input.manifest_bytes()).map_err(command_failed)?;
        return Ok(release_input_outcome(&destination, &input));
    }
    if handoff {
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

fn validate_rebuild_args(args: &serde_json::Value) -> CliCoreResult<()> {
    let options = args
        .get("options")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| CliCoreError::InvalidInput {
            message: "core rebuild expects normalized command options".to_string(),
        })?;
    if let Some(key) = options.keys().find(|key| {
        !matches!(
            key.as_str(),
            "build_id"
                | "handoff"
                | "release_input"
                | "release_overlay_cas"
                | "platform_source_digest"
                | "release_overlay_digest"
                | "dry_run"
        )
    }) {
        return Err(CliCoreError::InvalidInput {
            message: format!("unknown core rebuild option --{}", key.replace('_', "-")),
        });
    }
    if args.get("positionals").is_some_and(
        |positionals| !matches!(positionals.as_array(), Some(values) if values.is_empty()),
    ) {
        return Err(CliCoreError::InvalidInput {
            message: "core rebuild does not accept positional arguments".to_string(),
        });
    }
    Ok(())
}

fn build_id(args: &serde_json::Value) -> CliCoreResult<Option<Uuid>> {
    match args
        .get("options")
        .and_then(|options| options.get("build_id"))
    {
        None => Ok(None),
        Some(value) => {
            let raw = value.as_str().ok_or_else(|| CliCoreError::InvalidInput {
                message: "--build-id must be a UUID".to_string(),
            })?;
            Uuid::parse_str(raw)
                .map(Some)
                .map_err(|error| CliCoreError::InvalidInput {
                    message: format!("invalid build_id '{raw}': {error}"),
                })
        }
    }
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

fn release_input_path(args: &serde_json::Value) -> CliCoreResult<Option<PathBuf>> {
    match args
        .get("options")
        .and_then(|options| options.get("release_input"))
    {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(|value| Some(PathBuf::from(value)))
            .ok_or_else(|| CliCoreError::InvalidInput {
                message: "--release-input must name a new output file".to_string(),
            }),
    }
}

fn release_input_outcome(
    destination: &Path,
    input: &rustok_build::BuildCandidateReleaseInput,
) -> CommandOutcome {
    CommandOutcome::success("Candidate manifest prepared; no build or deployment performed")
        .with_data(serde_json::json!({
            "contract": "platform_composition_release_input_v1",
            "manifest_path": destination,
            "manifest_sha256": input.manifest_sha256(),
            "candidate": input.handoff(),
        }))
}

struct ReleaseOverlayOptions {
    cas_root: PathBuf,
    platform_source_digest: String,
    overlay_digest: Option<String>,
}

fn release_overlay_options(
    args: &serde_json::Value,
) -> CliCoreResult<Option<ReleaseOverlayOptions>> {
    let options = &args["options"];
    match (
        options.get("release_overlay_cas"),
        options.get("platform_source_digest"),
        options.get("release_overlay_digest"),
    ) {
        (None, None, None) => Ok(None),
        (Some(cas), Some(digest), overlay) => {
            let cas_root = cas.as_str().map(PathBuf::from).filter(|path| path.is_absolute())
                .ok_or_else(|| CliCoreError::InvalidInput {
                    message: "--release-overlay-cas must be an absolute path".to_string(),
                })?;
            let platform_source_digest = digest.as_str().filter(|value| !value.trim().is_empty())
                .ok_or_else(|| CliCoreError::InvalidInput {
                    message: "--platform-source-digest must name the pinned code archive digest".to_string(),
                })?;
            let overlay_digest = overlay.map(|input| {
                input.as_str().filter(|value| !value.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| CliCoreError::InvalidInput {
                        message: "--release-overlay-digest must name the pinned overlay digest".to_string(),
                    })
            }).transpose()?;
            Ok(Some(ReleaseOverlayOptions {
                cas_root,
                platform_source_digest: platform_source_digest.to_owned(),
                overlay_digest,
            }))
        }
        _ => Err(CliCoreError::InvalidInput {
            message: "CAS overlay operations require both --release-overlay-cas and --platform-source-digest".to_string(),
        }),
    }
}

fn write_release_input(destination: &Path, contents: &[u8]) -> std::io::Result<()> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(())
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
    use super::{
        build_id, handoff_requested, release_input_path, release_overlay_options,
        validate_rebuild_args, write_release_input,
    };

    #[test]
    fn overlay_options_are_explicit_and_never_fall_back_to_execution() {
        for options in [
            serde_json::json!({"platform_source_digest": "sha256:example"}),
            serde_json::json!({"release_overlay_cas": "/srv/cas"}),
            serde_json::json!({"release_overlay_digest": "sha256:example"}),
            serde_json::json!({"release_overlay_cas": "relative", "platform_source_digest": "sha256:example"}),
        ] {
            assert!(release_overlay_options(&serde_json::json!({"options": options})).is_err());
        }
        let args = serde_json::json!({"options": {
            "release_overlay_cas": "/srv/cas",
            "platform_source_digest": "sha256:example",
        }});
        validate_rebuild_args(&args).unwrap();
        let parsed = release_overlay_options(&args).unwrap().unwrap();
        assert_eq!(parsed.platform_source_digest, "sha256:example");
    }

    #[tokio::test]
    async fn incomplete_overlay_read_is_rejected_before_claiming_any_build() {
        let options = serde_json::json!({"options": {
            "build_id": uuid::Uuid::new_v4().to_string(),
            "release_overlay_cas": "/srv/cas",
            "platform_source_digest": format!("sha256:{}", "a".repeat(64)),
            "release_overlay_digest": format!("sha256:{}", "b".repeat(64)),
        }});
        // A database without build tables also catches accidental claims or reads:
        // they would return a database error instead of the expected input error.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let error = super::execute(&db, &options, false).await.unwrap_err();
        assert!(
            matches!(error, rustok_cli_core::CliCoreError::InvalidInput { message }
            if message.contains("--release-input"))
        );
    }

    #[test]
    fn handoff_is_explicit_and_boolean() {
        assert!(!handoff_requested(&serde_json::json!({"options": {}})).unwrap());
        assert!(handoff_requested(&serde_json::json!({"options": {"handoff": true}})).unwrap());
        assert!(handoff_requested(&serde_json::json!({"options": {"handoff": "yes"}})).is_err());
    }

    #[test]
    fn release_input_file_is_explicit_and_never_overwrites() {
        assert!(
            release_input_path(&serde_json::json!({"options": {"release_input": true}})).is_err()
        );
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("candidate.toml");
        write_release_input(&destination, b"immutable").unwrap();
        assert!(write_release_input(&destination, b"replacement").is_err());
        assert_eq!(std::fs::read(destination).unwrap(), b"immutable");
    }

    #[test]
    fn misspelled_release_input_does_not_execute_a_queued_build() {
        assert!(
            validate_rebuild_args(&serde_json::json!({"options": {"release_inpt": "x"}})).is_err()
        );
        assert!(
            validate_rebuild_args(&serde_json::json!({"options": {}, "positionals": ["x"]}))
                .is_err()
        );
        assert!(build_id(&serde_json::json!({"options": {"build_id": true}})).is_err());
        assert!(validate_rebuild_args(&serde_json::json!({"options": {}})).is_ok());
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
