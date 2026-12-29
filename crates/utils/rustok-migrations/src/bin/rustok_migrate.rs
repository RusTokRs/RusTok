#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{
    env,
    error::Error,
    fs::File,
    io::{self, Read},
    path::PathBuf,
};

use rustok_backup::{ControlDatabaseConfig, RecoveryLedger, RecoveryOperationBinding};
use rustok_migrations::{
    InstallationSchema,
    execution::{
        ExecutionPhase, RestoredHistoryCandidate, RestoredOwnerCoverageBundle,
        RestoredPhasePreview, StandardScopeCompletionReceipt, StandardScopeExecutionAuthorization,
        StandardScopeSchemaEvidence, StandardScopeVerificationAttestation,
        StandardScopeVerificationContext, StepRunner, observe_standard_scope_schema_reference,
        review_restored_history_candidate, review_standard_scope_request,
        verify_attested_standard_scope_recovery, verify_standard_scope_completion,
        verify_standard_scope_schema,
    },
    installation_inventory, pending_installation_migrations,
    verification::APPLIED_STEP_PREFIX,
};
use sea_orm_migration::sea_orm::Database;

const PHASE_LIMIT: u64 = 1024 * 1024;
const USAGE: &str = "usage: rustok-migrate <up [--phase <json-file> | --schema iggy]|status|review-restored-history --schema standard|iggy --archive-sha256 <sha256> --target-manifest-sha256 <sha256> --acknowledge <sha256> <candidate.json>|review-standard-scope --acknowledge <sha256> <request.json>|restore-standard-scope --isolated-target --acknowledge <sha256> --authorization <permit.json> --completion <receipt.json> <request.json>|verify-standard-scope-completion --isolated-target --acknowledge <sha256> --authorization <permit.json> --completion <receipt.json> <request.json>|observe-standard-scope-schema --writers-drained --pg-dump <pg_dump>|verify-standard-scope-schema --isolated-target --writers-drained --acknowledge <sha256> --authorization <permit.json> --completion <receipt.json> --schema-evidence <schema.json> --pg-dump <pg_dump> <request.json>|verify-standard-scope-recovery --isolated-target --writers-drained --acknowledge <sha256> --authorization <permit.json> --completion <receipt.json> --schema-evidence <schema.json> --pg-dump <pg_dump> --coverage <bundle.json> --attestation <verification.json> <request.json>|restore-phase --schema standard|iggy --isolated-target --acknowledge <sha256> <request.json>>";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Up {
        phase: Option<PathBuf>,
    },
    InitializeIggy,
    Status,
    ExecuteStandardScope {
        acknowledgement: String,
        authorization: PathBuf,
        completion: PathBuf,
        path: PathBuf,
    },
    VerifyStandardScopeCompletion {
        acknowledgement: String,
        authorization: PathBuf,
        completion: PathBuf,
        path: PathBuf,
    },
    ObserveStandardScopeSchema {
        pg_dump: PathBuf,
    },
    VerifyStandardScopeSchema {
        acknowledgement: String,
        authorization: PathBuf,
        completion: PathBuf,
        evidence: PathBuf,
        pg_dump: PathBuf,
        coverage: Option<(PathBuf, PathBuf)>,
        path: PathBuf,
    },
    ReviewRestoredHistory {
        schema: InstallationSchema,
        archive_sha256: String,
        target_manifest_sha256: String,
        acknowledgement: String,
        path: PathBuf,
    },
    ReviewStandardScope {
        acknowledgement: String,
        path: PathBuf,
    },
    RestorePhase {
        schema: InstallationSchema,
        acknowledgement: String,
        path: PathBuf,
    },
}

fn invalid_input(message: impl Into<String>) -> Box<dyn Error + Send + Sync> {
    io::Error::new(io::ErrorKind::InvalidInput, message.into()).into()
}

fn parse_command(arguments: &[String]) -> Result<Command, Box<dyn Error + Send + Sync>> {
    match arguments {
        [command] if command == "up" => Ok(Command::Up { phase: None }),
        [command, flag, path]
            if command == "up" && flag == "--phase" && !path.trim().is_empty() =>
        {
            Ok(Command::Up {
                phase: Some(path.into()),
            })
        }
        [command, flag, value] if command == "up" && flag == "--schema" && value == "iggy" => {
            Ok(Command::InitializeIggy)
        }
        [
            command,
            schema_flag,
            schema,
            isolated,
            ack_flag,
            acknowledgement,
            path,
        ] if command == "restore-phase"
            && schema_flag == "--schema"
            && isolated == "--isolated-target"
            && ack_flag == "--acknowledge"
            && !acknowledgement.trim().is_empty()
            && !path.trim().is_empty() =>
        {
            let schema = match schema.as_str() {
                "standard" => InstallationSchema::Standard,
                "iggy" => InstallationSchema::Iggy,
                _ => return Err(invalid_input("unknown restored target schema")),
            };
            Ok(Command::RestorePhase {
                schema,
                acknowledgement: acknowledgement.clone(),
                path: path.into(),
            })
        }
        [
            command,
            isolated,
            ack_flag,
            acknowledgement,
            authorization_flag,
            authorization,
            completion_flag,
            completion,
            path,
        ] if matches!(
            command.as_str(),
            "restore-standard-scope" | "verify-standard-scope-completion"
        ) && isolated == "--isolated-target"
            && ack_flag == "--acknowledge"
            && authorization_flag == "--authorization"
            && completion_flag == "--completion"
            && !completion.trim().is_empty()
            && !acknowledgement.trim().is_empty()
            && !authorization.trim().is_empty()
            && !path.trim().is_empty() =>
        {
            if command == "restore-standard-scope" {
                Ok(Command::ExecuteStandardScope {
                    acknowledgement: acknowledgement.clone(),
                    authorization: authorization.into(),
                    completion: completion.into(),
                    path: path.into(),
                })
            } else {
                Ok(Command::VerifyStandardScopeCompletion {
                    acknowledgement: acknowledgement.clone(),
                    authorization: authorization.into(),
                    completion: completion.into(),
                    path: path.into(),
                })
            }
        }
        [command, drained, flag, pg_dump]
            if command == "observe-standard-scope-schema"
                && drained == "--writers-drained"
                && flag == "--pg-dump"
                && !pg_dump.trim().is_empty() =>
        {
            Ok(Command::ObserveStandardScopeSchema {
                pg_dump: pg_dump.into(),
            })
        }
        [
            command,
            isolated,
            drained,
            ack_flag,
            acknowledgement,
            authorization_flag,
            authorization,
            completion_flag,
            completion,
            evidence_flag,
            evidence,
            dump_flag,
            pg_dump,
            path,
        ] if command == "verify-standard-scope-schema"
            && isolated == "--isolated-target"
            && drained == "--writers-drained"
            && ack_flag == "--acknowledge"
            && authorization_flag == "--authorization"
            && completion_flag == "--completion"
            && evidence_flag == "--schema-evidence"
            && dump_flag == "--pg-dump"
            && [
                acknowledgement,
                authorization,
                completion,
                evidence,
                pg_dump,
                path,
            ]
            .iter()
            .all(|arg| !arg.trim().is_empty()) =>
        {
            Ok(Command::VerifyStandardScopeSchema {
                acknowledgement: acknowledgement.clone(),
                authorization: authorization.into(),
                completion: completion.into(),
                evidence: evidence.into(),
                pg_dump: pg_dump.into(),
                coverage: None,
                path: path.into(),
            })
        }
        [
            command,
            isolated,
            drained,
            ack_flag,
            acknowledgement,
            authorization_flag,
            authorization,
            completion_flag,
            completion,
            evidence_flag,
            evidence,
            dump_flag,
            pg_dump,
            coverage_flag,
            coverage,
            attestation_flag,
            attestation,
            path,
        ] if command == "verify-standard-scope-recovery"
            && isolated == "--isolated-target"
            && drained == "--writers-drained"
            && ack_flag == "--acknowledge"
            && authorization_flag == "--authorization"
            && completion_flag == "--completion"
            && evidence_flag == "--schema-evidence"
            && dump_flag == "--pg-dump"
            && coverage_flag == "--coverage"
            && attestation_flag == "--attestation"
            && [
                acknowledgement,
                authorization,
                completion,
                evidence,
                pg_dump,
                coverage,
                attestation,
                path,
            ]
            .iter()
            .all(|arg| !arg.trim().is_empty()) =>
        {
            Ok(Command::VerifyStandardScopeSchema {
                acknowledgement: acknowledgement.clone(),
                authorization: authorization.into(),
                completion: completion.into(),
                evidence: evidence.into(),
                pg_dump: pg_dump.into(),
                coverage: Some((coverage.into(), attestation.into())),
                path: path.into(),
            })
        }
        [
            command,
            schema_flag,
            schema,
            archive_flag,
            archive_sha256,
            target_flag,
            target_manifest_sha256,
            ack_flag,
            acknowledgement,
            path,
        ] if command == "review-restored-history"
            && schema_flag == "--schema"
            && archive_flag == "--archive-sha256"
            && target_flag == "--target-manifest-sha256"
            && ack_flag == "--acknowledge"
            && !path.trim().is_empty() =>
        {
            let schema = match schema.as_str() {
                "standard" => InstallationSchema::Standard,
                "iggy" => InstallationSchema::Iggy,
                _ => return Err(invalid_input("unknown restored target schema")),
            };
            if ![archive_sha256, target_manifest_sha256, acknowledgement]
                .iter()
                .all(|value| {
                    value.len() == 64
                        && value
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
            {
                return Err(invalid_input(
                    "pre-import review requires exact lowercase SHA-256 digests",
                ));
            }
            Ok(Command::ReviewRestoredHistory {
                schema,
                archive_sha256: archive_sha256.clone(),
                target_manifest_sha256: target_manifest_sha256.clone(),
                acknowledgement: acknowledgement.clone(),
                path: path.into(),
            })
        }
        [command, flag, acknowledgement, path]
            if command == "review-standard-scope"
                && flag == "--acknowledge"
                && !acknowledgement.trim().is_empty()
                && !path.trim().is_empty() =>
        {
            Ok(Command::ReviewStandardScope {
                acknowledgement: acknowledgement.clone(),
                path: path.into(),
            })
        }
        [command] if command == "status" => Ok(Command::Status),
        [] => Err(invalid_input(format!("missing command; {USAGE}"))),
        [command] => Err(invalid_input(format!(
            "unsupported command {command:?}; only up, status, review-restored-history, review-standard-scope, restore-standard-scope, verify-standard-scope-completion, observe-standard-scope-schema, verify-standard-scope-schema, verify-standard-scope-recovery and restore-phase are allowed",
        ))),
        _ => Err(invalid_input(format!("invalid arguments; {USAGE}"))),
    }
}

fn read_phase(reader: impl Read) -> Result<ExecutionPhase, Box<dyn Error + Send + Sync>> {
    let mut bytes = Vec::new();
    reader.take(PHASE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > PHASE_LIMIT {
        return Err(invalid_input("phase request exceeds 1 MiB"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn recovery_binding(
    preview: &RestoredPhasePreview,
    permit: &StandardScopeExecutionAuthorization,
) -> RecoveryOperationBinding {
    RecoveryOperationBinding {
        operation_id: permit.payload.operation_id,
        actor_id: permit.payload.actor_id,
        reviewed_request_sha256: preview.acknowledgement_sha256.clone(),
        archive_sha256: preview.request.archive_sha256.clone(),
        target_release_receipt_digest: permit.payload.target_release_receipt_digest.clone(),
        target_database: preview.request.phase.isolated_database.clone(),
        target_identity: preview.request.phase.database_identity.clone(),
    }
}

async fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    let command = parse_command(&arguments)?;
    if let Command::ReviewRestoredHistory {
        schema,
        archive_sha256,
        target_manifest_sha256,
        acknowledgement,
        path,
    } = &command
    {
        let candidate = RestoredHistoryCandidate::read(File::open(path)?)?;
        let inventory = schema.inventory()?;
        let review = review_restored_history_candidate(
            &inventory,
            &candidate,
            archive_sha256,
            target_manifest_sha256,
            acknowledgement,
        )?;
        println!("{}", serde_json::to_string_pretty(&review)?);
        return Ok(());
    }
    if let Command::ReviewStandardScope {
        acknowledgement,
        path,
    } = &command
    {
        let preview = RestoredPhasePreview::read(File::open(path)?)?;
        let inventory = InstallationSchema::Standard.inventory()?;
        let review = review_standard_scope_request(&inventory, &preview, acknowledgement)?;
        println!("{}", serde_json::to_string_pretty(&review)?);
        return Ok(());
    }
    let database_url = env::var("DATABASE_URL")
        .map_err(|_| invalid_input("DATABASE_URL must be set for rustok-migrate"))?;
    if database_url.trim().is_empty() {
        return Err(invalid_input("DATABASE_URL must not be empty"));
    }
    if let Command::ObserveStandardScopeSchema { pg_dump } = &command {
        let inventory = InstallationSchema::Standard.inventory()?;
        let evidence =
            observe_standard_scope_schema_reference(&database_url, &inventory, pg_dump).await?;
        println!("{}", serde_json::to_string_pretty(&evidence)?);
        return Ok(());
    }
    if let Command::VerifyStandardScopeSchema {
        acknowledgement,
        authorization,
        completion,
        evidence,
        pg_dump,
        coverage,
        path,
    } = &command
    {
        let trusted_key = env::var("RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY").map_err(|_| {
            invalid_input("independent RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY is required")
        })?;
        let verification_trust = if coverage.is_some() {
            Some((
                env::var("RUSTOK_RESTORE_VERIFICATION_PUBLIC_KEY").map_err(|_| {
                    invalid_input("independent RUSTOK_RESTORE_VERIFICATION_PUBLIC_KEY is required")
                })?,
                env::var("RUSTOK_RESTORE_VERIFICATION_POLICY_REVISION").map_err(|_| {
                    invalid_input(
                        "independent RUSTOK_RESTORE_VERIFICATION_POLICY_REVISION is required",
                    )
                })?,
            ))
        } else {
            None
        };
        let preview = RestoredPhasePreview::read(File::open(path)?)?;
        let permit = StandardScopeExecutionAuthorization::read(File::open(authorization)?)?;
        let receipt = StandardScopeCompletionReceipt::read(File::open(completion)?)?;
        let evidence = StandardScopeSchemaEvidence::read(File::open(evidence)?)?;
        if let Some((coverage_path, attestation_path)) = coverage {
            let (verification_key, verification_policy_revision) = verification_trust
                .ok_or_else(|| invalid_input("independent verification trust required"))?;
            let coverage = RestoredOwnerCoverageBundle::read(File::open(coverage_path)?)?;
            let attestation =
                StandardScopeVerificationAttestation::read(File::open(attestation_path)?)?;
            let report = verify_attested_standard_scope_recovery(
                &database_url,
                InstallationSchema::Standard.inventory()?,
                StandardScopeVerificationContext {
                    preview: &preview,
                    acknowledgement,
                    execution: &permit,
                    execution_key: &trusted_key,
                    completion: &receipt,
                    schema: &evidence,
                    pg_dump,
                    coverage: &coverage,
                    attestation: &attestation,
                    verification_key: &verification_key,
                    verification_policy_revision: &verification_policy_revision,
                },
            )
            .await?;
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let binding = recovery_binding(&preview, &permit);
            let report_digest = rustok_api::manifest_hash::hash_manifest(&report)?;
            let recorded = ledger
                .record_verified(&binding, &receipt.receipt_sha256, &report_digest)
                .await;
            let close = ledger.close().await;
            match (recorded, close) {
                (Ok(_), Ok(())) => {}
                (Err(error), Ok(())) | (Ok(_), Err(error)) => return Err(error.into()),
                (Err(error), Err(cleanup)) => {
                    return Err(io::Error::other(format!(
                        "{error}; Backup control cleanup: {cleanup}"
                    ))
                    .into());
                }
            }
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            verify_standard_scope_schema(
                &database_url,
                InstallationSchema::Standard.inventory()?,
                &preview,
                acknowledgement,
                &permit,
                &trusted_key,
                &receipt,
                &evidence,
                pg_dump,
            )
            .await?;
            println!(
                "isolated Standard scope terminal journal and schema definitions match signed reference; owner-data, storage and serving not authorized"
            );
        }
        return Ok(());
    }
    if let Command::VerifyStandardScopeCompletion {
        acknowledgement,
        authorization,
        completion,
        path,
    } = &command
    {
        let trusted_key = env::var("RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY").map_err(|_| {
            invalid_input("independent RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY is required")
        })?;
        let preview = RestoredPhasePreview::read(File::open(path)?)?;
        let permit = StandardScopeExecutionAuthorization::read(File::open(authorization)?)?;
        let receipt = StandardScopeCompletionReceipt::read(File::open(completion)?)?;
        verify_standard_scope_completion(
            &database_url,
            InstallationSchema::Standard.inventory()?,
            &preview,
            acknowledgement,
            &permit,
            &trusted_key,
            &receipt,
        )
        .await?;
        println!(
            "isolated Standard scope terminal journal matches historical signed request and live target; schema, storage and serving not authorized"
        );
        return Ok(());
    }
    if let Command::ExecuteStandardScope {
        acknowledgement,
        authorization,
        completion,
        path,
    } = &command
    {
        let trusted_key = env::var("RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY").map_err(|_| {
            invalid_input("independent RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY is required")
        })?;
        // Check the intended new receipt destination before any DB mutation.
        match std::fs::symlink_metadata(completion) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(invalid_input(
                    "scope completion destination already exists; choose a new private path",
                ));
            }
        }
        let parent = completion
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        tempfile::NamedTempFile::new_in(parent)?;
        let preview = RestoredPhasePreview::read(File::open(path)?)?;
        let permit = StandardScopeExecutionAuthorization::read(File::open(authorization)?)?;
        let inventory = InstallationSchema::Standard.inventory()?;
        let binding = recovery_binding(&preview, &permit);
        let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
        let runner = StepRunner::connect_authorized_standard_scope(
            &database_url,
            inventory,
            preview,
            acknowledgement,
            &permit,
            &trusted_key,
        )
        .await?;
        return drive_scope_runner(runner, completion, ledger, binding).await;
    }
    // The explicitly selected target's executable inventory is compared to
    // the acknowledged export before connecting to the restored database.
    if let Command::RestorePhase {
        schema,
        acknowledgement,
        path,
    } = &command
    {
        let preview = RestoredPhasePreview::read(File::open(path)?)?;
        let inventory = schema.inventory()?;
        let runner = StepRunner::connect_acknowledged_restored_phase(
            &database_url,
            inventory,
            preview,
            acknowledgement,
        )
        .await?;
        return drive_runner(
            runner,
            "isolated restored migration phase complete; serving not authorized",
        )
        .await;
    }
    let database = Database::connect(&database_url).await?;
    if command == Command::Status {
        let pending = pending_installation_migrations(&database).await?;
        if pending.is_empty() {
            println!("all migrations are applied");
            return Ok(());
        }
        return Err(invalid_input(format!(
            "{} migration(s) are pending",
            pending.len(),
        )));
    }

    let requested = (command == Command::InitializeIggy).then_some(InstallationSchema::Iggy);
    let inventory = installation_inventory(&database, requested).await?;
    database.close().await?;
    match command {
        Command::Up { phase } => run_up(&database_url, phase, inventory).await,
        Command::InitializeIggy => run_up(&database_url, None, inventory).await,
        Command::Status
        | Command::RestorePhase { .. }
        | Command::ReviewRestoredHistory { .. }
        | Command::ReviewStandardScope { .. }
        | Command::ExecuteStandardScope { .. }
        | Command::VerifyStandardScopeCompletion { .. }
        | Command::ObserveStandardScopeSchema { .. }
        | Command::VerifyStandardScopeSchema { .. } => {
            unreachable!("command returned before selecting the ordinary write plan")
        }
    }
}

async fn run_up(
    database_url: &str,
    phase: Option<PathBuf>,
    inventory: rustok_migrations::MigrationInventory,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let bounded = phase.is_some();
    let runner = match phase {
        Some(path) => {
            StepRunner::connect_phase(
                database_url,
                inventory.into_migrations(),
                read_phase(File::open(path)?)?,
            )
            .await?
        }
        None => StepRunner::connect(database_url, inventory.into_migrations()).await?,
    };
    drive_runner(
        runner,
        if bounded {
            "requested migration phase is complete"
        } else {
            "all migrations are applied"
        },
    )
    .await
}

async fn drive_scope_runner(
    mut runner: StepRunner,
    completion: &std::path::Path,
    ledger: RecoveryLedger,
    binding: RecoveryOperationBinding,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let result: Result<(), Box<dyn Error + Send + Sync>> = async {
        ledger.begin(&binding).await?;
        while let Some(name) = runner.apply_next().await? {
            println!("{APPLIED_STEP_PREFIX}{name}");
        }
        let receipt = runner.observe_standard_scope_completion().await?;
        receipt.write_new(completion)?;
        ledger
            .record_migrated(&binding, &receipt.receipt_sha256)
            .await?;
        Ok(())
    }
    .await;
    let close = runner.close().await;
    let ledger_close = ledger.close().await;
    let execution: Result<(), Box<dyn Error + Send + Sync>> = match (result, close) {
        (Err(error), Err(cleanup)) => {
            Err(io::Error::other(format!("{error}; migration cleanup: {cleanup}")).into())
        }
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(error.into()),
        (Ok(()), Ok(())) => Ok(()),
    };
    match (execution, ledger_close) {
        (Ok(()), Ok(())) => {}
        (Err(error), Ok(())) => return Err(error),
        (Ok(()), Err(error)) => return Err(error.into()),
        (Err(error), Err(cleanup)) => {
            return Err(
                io::Error::other(format!("{error}; Backup control cleanup: {cleanup}")).into(),
            );
        }
    }
    println!(
        "isolated Standard scope data migrations complete; receipt and independent journal saved; serving not authorized"
    );
    Ok(())
}

async fn drive_runner(
    mut runner: StepRunner,
    completion: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let result = async {
        while let Some(name) = runner.apply_next().await? {
            println!("{APPLIED_STEP_PREFIX}{name}");
        }
        Ok::<_, rustok_migrations::execution::ExecutionError>(())
    }
    .await;
    let close = runner.close().await;
    match (result, close) {
        (Err(error), Err(cleanup)) => {
            return Err(io::Error::other(format!("{error}; session cleanup: {cleanup}")).into());
        }
        (Err(error), _) | (_, Err(error)) => return Err(error.into()),
        (Ok(()), Ok(())) => {}
    }
    println!("{completion}");
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("rustok migration command failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, PHASE_LIMIT, parse_command, read_phase};

    #[test]
    fn accepts_only_non_destructive_commands() {
        assert_eq!(
            parse_command(&["up".to_string()]).unwrap(),
            Command::Up { phase: None }
        );
        assert_eq!(
            parse_command(&["status".to_string()]).unwrap(),
            Command::Status
        );
        for forbidden in ["down", "fresh", "reset", "refresh"] {
            assert!(parse_command(&[forbidden.to_string()]).is_err());
        }
        assert!(parse_command(&[]).is_err());
        assert!(parse_command(&["up".to_string(), "extra".to_string()]).is_err());
    }

    #[test]
    fn fresh_iggy_selection_requires_an_explicit_up_command() {
        let parse = |arguments: &[&str]| {
            parse_command(&arguments.iter().map(|s| (*s).into()).collect::<Vec<_>>())
        };
        assert_eq!(
            parse(&["up", "--schema", "iggy"]).unwrap(),
            Command::InitializeIggy
        );
        assert!(parse(&["status", "--schema", "iggy"]).is_err());
        assert!(parse(&["up", "--schema", "unknown"]).is_err());
        assert!(parse(&["up", "--phase", "phase.json", "--schema", "iggy"]).is_err());
    }

    #[test]
    fn phase_requires_an_explicit_file_on_up() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).into())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_command(&args(&["up", "--phase", "phase.json"])).unwrap(),
            Command::Up {
                phase: Some("phase.json".into())
            }
        );
        for values in [
            vec!["up", "--phase"],
            vec!["up", "--phase", " "],
            vec!["status", "--phase", "phase.json"],
            vec!["up", "--through", "tail"],
            vec!["up", "--phase", "phase.json", "extra"],
        ] {
            assert!(parse_command(&args(&values)).is_err());
        }
    }

    #[test]
    fn restore_phase_requires_explicit_schema_isolation_and_acknowledgement() {
        let parse =
            |args: &[&str]| parse_command(&args.iter().map(|s| (*s).into()).collect::<Vec<_>>());
        assert!(matches!(
            parse(&[
                "restore-phase",
                "--schema",
                "standard",
                "--isolated-target",
                "--acknowledge",
                "sha",
                "request.json"
            ]),
            Ok(Command::RestorePhase { .. })
        ));
        assert!(
            parse(&[
                "restore-phase",
                "--schema",
                "standard",
                "--acknowledge",
                "sha",
                "request.json"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "restore-phase",
                "--schema",
                "unknown",
                "--isolated-target",
                "--acknowledge",
                "sha",
                "request.json"
            ])
            .is_err()
        );
        assert!(parse(&["restore-phase", "request.json"]).is_err());
        let sha = "a".repeat(64);
        assert!(matches!(
            parse(&[
                "review-restored-history",
                "--schema",
                "standard",
                "--archive-sha256",
                &sha,
                "--target-manifest-sha256",
                &sha,
                "--acknowledge",
                &sha,
                "candidate.json"
            ]),
            Ok(Command::ReviewRestoredHistory { .. })
        ));
        assert!(
            parse(&[
                "review-restored-history",
                "--schema",
                "standard",
                "--archive-sha256",
                &sha,
                "--target-manifest-sha256",
                &sha,
                "--acknowledge",
                "invalid",
                "candidate.json"
            ])
            .is_err()
        );
        assert!(parse(&["review-restored-history", "candidate.json"]).is_err());
    }

    #[test]
    fn phase_file_is_strict_and_bounded() {
        let phase =
            read_phase(br#"{"expected_prefix":["create"],"steps":["backfill"]}"#.as_slice())
                .unwrap();
        assert_eq!(phase.expected_prefix, ["create"]);
        assert_eq!(phase.steps, ["backfill"]);
        for json in [
            "{}",
            r#"{"steps":["backfill"]}"#,
            r#"{"expected_prefix":[],"steps":["create"],"approved":true}"#,
            r#"{"expected_prefix":[],"steps":[],"steps":["create"]}"#,
            r#"{"expected_prefix":[],"steps":["create"]} trailing"#,
        ] {
            assert!(read_phase(json.as_bytes()).is_err());
        }
        // This is valid JSON with leading whitespace: without the input bound
        // it would deserialize successfully rather than fail for another reason.
        let mut oversized = vec![b' '; PHASE_LIMIT as usize];
        oversized.extend_from_slice(br#"{"expected_prefix":[],"steps":["create"]}"#);
        assert!(
            read_phase(oversized.as_slice())
                .unwrap_err()
                .to_string()
                .contains("exceeds 1 MiB")
        );
    }
}
