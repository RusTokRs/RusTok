use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, BufReader, Write},
    path::Path,
};

#[derive(serde::Serialize)]
struct PreviewReport {
    #[serde(flatten)]
    composition: rustok_backup_archive::RestoreCompositionPreview,
    source_migration_journal: rustok_backup_archive::MigrationJournal,
    migration_name_preview: Option<rustok_backup_archive::MigrationNamePreview>,
    identity_preview: rustok_backup_archive::IdentityPreview,
    forward_review: rustok_backup_archive::ForwardReview,
    source_identity_evidence: Option<rustok_backup_archive::IdentityEvidence>,
    target_identity_evidence: Option<rustok_backup_archive::IdentityEvidence>,
}

fn open_archive(path: &Path) -> Result<BufReader<File>> {
    let file = File::open(path).context("open archive")?;
    ensure!(file.metadata()?.is_file(), "archive must be a regular file");
    Ok(BufReader::new(file))
}

fn excluded_modules(args: &[OsString]) -> Result<Vec<String>> {
    args.iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .context("excluded module slug must be UTF-8")
        })
        .collect()
}

fn storage_executor() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (manifest, outcome) = match args.as_slice() {
        #[cfg(all(feature = "catalog-control", unix))]
        [command, fenced, worker_flag, worker, evidence]
            if command == "schedule-tick"
                && fenced == "--external-writers-fenced"
                && worker_flag == "--worker-id" =>
        {
            use rustok_backup_archive::schedule_worker;
            let worker = worker.to_str().context("invalid worker UUID")?;
            rustok_backup::ScheduledCaptureRequest::for_worker(worker, 1)?;
            let result = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let outcome = schedule_worker::tick(&ledger, worker, Path::new(evidence)).await;
                ledger.close().await?;
                outcome
            })?;
            schedule_worker::emit(&result)?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [
            command,
            fenced,
            worker_flag,
            worker,
            poll_flag,
            poll,
            evidence,
        ] if command == "schedule-worker"
            && fenced == "--external-writers-fenced"
            && worker_flag == "--worker-id"
            && poll_flag == "--poll-seconds" =>
        {
            use rustok_backup_archive::schedule_worker;
            let worker = worker.to_str().context("invalid worker UUID")?;
            let poll = poll.to_str().context("invalid poll interval")?.parse()?;
            storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let outcome =
                    schedule_worker::run(&ledger, worker, Path::new(evidence), poll).await;
                ledger.close().await?;
                outcome
            })?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [command, claim_flag, claim, actor_flag, actor, confirm]
            if command == "reconcile-writers"
                && claim_flag == "--claim-id"
                && actor_flag == "--actor-id"
                && confirm == "--confirm-no-capture-running" =>
        {
            use rustok_backup_archive::docker_drain::{DockerWriterConfig, reconcile_writer_drain};
            let request = rustok_backup::WriterReconcileRequest {
                claim_id: claim.to_str().context("invalid claim UUID")?.parse()?,
                actor_id: actor.to_str().context("invalid actor UUID")?.parse()?,
            };
            let result = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let outcome =
                    reconcile_writer_drain(&ledger, &request, DockerWriterConfig::from_env()?)
                        .await;
                ledger.close().await?;
                outcome
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&result)?
            )?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [
            command,
            drained,
            claim_flag,
            claim,
            worker_flag,
            worker,
            revision_flag,
            revision,
            staging,
        ] if (command == "capture-due"
            || command == "capture-due-local"
            || command == "capture-due-managed-local")
            && ((command == "capture-due-managed-local"
                && drained == "--external-writers-drained")
                || (command != "capture-due-managed-local" && drained == "--writers-drained"))
            && claim_flag == "--claim-id"
            && worker_flag == "--worker-id"
            && revision_flag == "--revision" =>
        {
            use rustok_backup_archive::{
                docker_drain::DockerWriterConfig,
                local_capture::LocalCaptureRoot,
                scheduled_capture::{
                    capture_due_local_quiesced, capture_due_managed_local, capture_due_quiesced,
                    configured_source,
                },
                vault::LocalVault,
            };
            let request = rustok_backup::ScheduledCaptureRequest {
                claim_id: claim
                    .to_str()
                    .context("claim UUID must be UTF-8")?
                    .parse()?,
                worker_id: worker
                    .to_str()
                    .context("worker UUID must be UTF-8")?
                    .parse()?,
                revision: revision
                    .to_str()
                    .context("revision must be UTF-8")?
                    .parse()?,
            };
            let result = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let result = if command == "capture-due-managed-local" {
                    capture_due_managed_local(
                        &ledger,
                        &request,
                        configured_source()?,
                        LocalCaptureRoot::from_env()?,
                        Path::new(staging).to_path_buf(),
                        std::env::var("RUSTOK_BACKUP_CAPTURE_POSTGRES_MAJOR")?.parse()?,
                        LocalVault::from_env()?,
                        DockerWriterConfig::from_env()?,
                    )
                    .await
                } else if command == "capture-due-local" {
                    capture_due_local_quiesced(
                        &ledger,
                        &request,
                        configured_source()?,
                        LocalCaptureRoot::from_env()?,
                        Path::new(staging).to_path_buf(),
                        std::env::var("RUSTOK_BACKUP_CAPTURE_POSTGRES_MAJOR")?.parse()?,
                        LocalVault::from_env()?,
                    )
                    .await
                } else {
                    capture_due_quiesced(
                        &ledger,
                        &request,
                        configured_source()?,
                        Path::new(staging).to_path_buf(),
                        LocalVault::from_env()?,
                    )
                    .await
                };
                ledger.close().await?;
                result
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&result)?
            )?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [command, confirm] if command == "vault-enroll" && confirm == "--confirm" => {
            use rustok_backup_archive::vault::LocalVault;
            let vault = LocalVault::from_env()?;
            ensure!(
                vault.is_empty()?,
                "enrollment requires an empty private vault root"
            );
            storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                ledger.register_vault(vault.pin()).await?;
                ledger.close().await
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(vault.pin())?
            )?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [command, flag, expected, path]
            if command == "catalog-store" && flag == "--archive-sha256" =>
        {
            use rustok_backup_archive::vault::LocalVault;
            let expected = expected.to_str().context("archive SHA-256 must be UTF-8")?;
            let vault = LocalVault::from_env()?;
            let record = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                ledger.require_vault(vault.pin()).await?;
                let facts = ledger
                    .archive(expected)
                    .await?
                    .context("archive not registered")?
                    .facts;
                let record = if let Some(copy) = ledger.archive_copy(expected, vault.pin()).await? {
                    // A missing recorded copy is not implicitly recreated.
                    vault.verify(&facts)?;
                    copy
                } else {
                    vault.store(open_archive(Path::new(path))?, &facts)?;
                    ledger.record_copy(expected, vault.pin()).await?
                };
                ledger.close().await?;
                Ok::<_, anyhow::Error>(record)
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&record)?
            )?;
            return Ok(());
        }
        #[cfg(all(feature = "catalog-control", unix))]
        [command, flag, expected]
            if command == "catalog-verify-copy" && flag == "--archive-sha256" =>
        {
            use rustok_backup_archive::vault::LocalVault;
            let expected = expected.to_str().context("archive SHA-256 must be UTF-8")?;
            let vault = LocalVault::from_env()?;
            let record = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let record = ledger
                    .archive_copy(expected, vault.pin())
                    .await?
                    .context("archive copy not registered")?;
                let facts = ledger
                    .archive(expected)
                    .await?
                    .context("archive not registered")?
                    .facts;
                vault.verify(&facts)?;
                ledger.close().await?;
                Ok::<_, anyhow::Error>(record)
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&record)?
            )?;
            return Ok(());
        }
        #[cfg(feature = "catalog-control")]
        [command, flag, expected, path]
            if command == "catalog-register" && flag == "--archive-sha256" =>
        {
            let expected = expected.to_str().context("archive SHA-256 must be UTF-8")?;
            let (facts, passport) = rustok_backup_archive::verified_catalog_entry(
                open_archive(Path::new(path))?,
                expected,
            )?;
            let record = storage_executor()?.block_on(async {
                let ledger = rustok_backup::RecoveryLedger::connect(
                    rustok_backup::ControlDatabaseConfig::from_env()?,
                )
                .await?;
                let result = ledger.register_archive(&facts, &passport).await;
                ledger.close().await?;
                result
            })?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&record)?
            )?;
            return Ok(());
        }
        [command, path] if command == "verify" => (
            rustok_backup_archive::verify(open_archive(Path::new(path))?)?,
            "Integrity verified",
        ),
        [command] if command == "observe-migration-journal" => {
            let journal = rustok_backup_archive::observe_source_journal()?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&journal)?
            )?;
            return Ok(());
        }
        [command, path, target] | [command, path, target, _] | [command, path, target, _, _]
            if command == "preview-restore" =>
        {
            let manifest = rustok_backup_archive::verify(open_archive(Path::new(path))?)?;
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let report =
                rustok_backup_archive::preview_composition(&manifest.composition, &target)?;
            let migration_name_preview = args
                .get(3)
                .map(|path| {
                    rustok_backup_archive::preview_migration_names(
                        &manifest.migration_journal,
                        Path::new(path),
                    )
                })
                .transpose()?;
            let target_evidence = args
                .get(4)
                .map(|dir| {
                    rustok_backup_archive::IdentityEvidence::read(
                        Path::new(dir),
                        args.get(3).map(Path::new),
                        &manifest.migration_journal,
                    )
                })
                .transpose()?
                .flatten();
            let identity_preview = rustok_backup_archive::preview_identity(
                &manifest.composition,
                &target,
                &manifest.migration_journal,
                manifest.identity_evidence.as_ref(),
                target_evidence.as_ref(),
            )?;
            let forward_review = rustok_backup_archive::review_forward(
                &report,
                migration_name_preview.as_ref(),
                &identity_preview,
            );
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&PreviewReport {
                    composition: report,
                    source_migration_journal: manifest.migration_journal,
                    migration_name_preview,
                    identity_preview,
                    forward_review,
                    source_identity_evidence: manifest.identity_evidence,
                    target_identity_evidence: target_evidence,
                })?
            )?;
            return Ok(());
        }
        [
            command,
            mode,
            digest_flag,
            digest,
            archive,
            target,
            plan,
            evidence,
            exclusions @ ..,
        ] if command == "preview-restored-history" && digest_flag == "--archive-sha256" => {
            let sha = digest.to_str().context("invalid archive digest")?;
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let named = excluded_modules(exclusions)?;
            let (exclusions, review_scope_change) = match mode.to_str() {
                Some("--full") if named.is_empty() => (None, false),
                Some("--partial") if !named.is_empty() => (Some(named.as_slice()), false),
                Some("--standard-scope-full") if named.is_empty() => (None, true),
                Some("--standard-scope-partial") if !named.is_empty() => {
                    (Some(named.as_slice()), true)
                }
                _ => bail!(
                    "select explicit full or named partial recovery, with explicit Standard scope change mode when needed"
                ),
            };
            let candidate = rustok_backup_archive::preview_restored_history(
                open_archive(Path::new(archive))?,
                sha,
                &target,
                Path::new(plan),
                Path::new(evidence),
                exclusions,
                review_scope_change,
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&candidate)?
            )?;
            return Ok(());
        }
        [command, archive, target] if command == "preview-full-restore" => {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let preview = rustok_backup_archive::preview_full_restore(
                open_archive(Path::new(archive))?,
                &target,
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&preview)?
            )?;
            return Ok(());
        }
        [
            command,
            isolated,
            trusted,
            ack_flag,
            ack,
            archive,
            parent,
            target,
        ] if command == "restore-db-full"
            && isolated == "--isolated-target"
            && trusted == "--trusted-archive"
            && ack_flag == "--acknowledge" =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let ack = ack.to_str().context("acknowledgement must be UTF-8")?;
            let receipt = rustok_backup_archive::restore_database_full(
                open_archive(Path::new(archive))?,
                Path::new(parent),
                &target,
                ack,
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&receipt)?
            )?;
            return Ok(());
        }
        [command, mode, archive, staged, target, inventory, evidence]
            if command == "prepare-standard-scope-review"
                && (mode == "--full" || mode == "--partial") =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let preview = rustok_backup_archive::prepare_standard_scope_review(
                open_archive(Path::new(archive))?,
                Path::new(staged),
                &target,
                Path::new(inventory),
                Path::new(evidence),
                mode == "--partial",
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&preview)?
            )?;
            return Ok(());
        }
        [command, archive, staged, target, inventory, evidence]
            if command == "prepare-full-migrations" =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let preview = rustok_backup_archive::prepare_full_migration_request(
                open_archive(Path::new(archive))?,
                Path::new(staged),
                &target,
                Path::new(inventory),
                Path::new(evidence),
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&preview)?
            )?;
            return Ok(());
        }
        [command, archive, staged, target, inventory, evidence]
            if command == "prepare-partial-migrations" =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let preview = rustok_backup_archive::prepare_partial_migration_request(
                open_archive(Path::new(archive))?,
                Path::new(staged),
                &target,
                Path::new(inventory),
                Path::new(evidence),
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&preview)?
            )?;
            return Ok(());
        }
        [command, archive, target, excluded @ ..]
            if command == "preview-partial-restore" && !excluded.is_empty() =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let preview = rustok_backup_archive::preview_partial_restore(
                open_archive(Path::new(archive))?,
                &target,
                &excluded_modules(excluded)?,
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&preview)?
            )?;
            return Ok(());
        }
        [
            command,
            isolated,
            trusted,
            ack_flag,
            ack,
            archive,
            parent,
            target,
            excluded @ ..,
        ] if command == "restore-db-partial"
            && isolated == "--isolated-target"
            && trusted == "--trusted-archive"
            && ack_flag == "--acknowledge"
            && !excluded.is_empty() =>
        {
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let ack = ack.to_str().context("acknowledgement must be UTF-8")?;
            let receipt = rustok_backup_archive::restore_database_partial(
                open_archive(Path::new(archive))?,
                Path::new(parent),
                &target,
                &excluded_modules(excluded)?,
                ack,
            )?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&receipt)?
            )?;
            return Ok(());
        }
        [command, path, parent] if command == "stage-restore" => {
            let staged = rustok_backup_archive::stage_restore(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(io::stdout().lock(), "{}", staged.display())?;
            return Ok(());
        }
        [command, isolated, trusted, path, parent]
            if command == "restore-db"
                && isolated == "--isolated-target"
                && trusted == "--trusted-archive" =>
        {
            let result = rustok_backup_archive::restore_database(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(
                io::stdout().lock(),
                "Database: {}\nStaging: {}",
                result.database,
                result.staging.display()
            )?;
            return Ok(());
        }
        [command, drained, ack_flag, ack, archive, root]
            if command == "verify-local-storage"
                && drained == "--writers-drained"
                && ack_flag == "--archive-sha256" =>
        {
            let report =
                storage_executor()?.block_on(rustok_backup_archive::verify_local_storage(
                    open_archive(Path::new(archive))?,
                    Path::new(root),
                    ack.to_str().context("archive SHA-256 must be UTF-8")?,
                ))?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&report)?
            )?;
            return Ok(());
        }
        [command, path, parent] if command == "restore-local-storage" => {
            let storage =
                storage_executor()?.block_on(rustok_backup_archive::restore_local_storage(
                    open_archive(Path::new(path))?,
                    Path::new(parent),
                ))?;
            writeln!(io::stdout().lock(), "{}", storage.display())?;
            return Ok(());
        }
        [command, staging, destination] if command == "pack" => (
            rustok_backup_archive::pack(Path::new(staging), Path::new(destination))?,
            "Archive written and verified",
        ),
        [command, ack, staging, destination]
            if command == "capture" && ack == "--writers-drained" =>
        {
            (
                rustok_backup_archive::capture_quiesced(
                    Path::new(staging),
                    Path::new(destination),
                )?,
                "Database captured; archive written and verified",
            )
        }
        _ => bail!(
            "usage: rustok-backup-archive observe-migration-journal | verify <archive.tar> | preview-restore <archive.tar> <target-modules.toml> [target-migration-plan.json [target-evidence-dir]] | prepare-standard-scope-review --full|--partial <archive.tar> <receipt-staging-dir> <target-modules.toml> <target-migration-plan.json> <target-evidence-dir> | preview-restored-history --full|--partial|--standard-scope-full|--standard-scope-partial --archive-sha256 <sha256> <archive.tar> <target-modules.toml> <target-migration-plan.json> <target-evidence-dir> [missing-module...] | preview-full-restore <archive.tar> <target-modules.toml> | restore-db-full --isolated-target --trusted-archive --acknowledge <sha256> <archive.tar> <private-parent> <target-modules.toml> | prepare-full-migrations <archive.tar> <receipt-staging-dir> <target-modules.toml> <target-migration-plan.json> <target-evidence-dir> | preview-partial-restore <archive.tar> <target-modules.toml> <missing-module>... | prepare-partial-migrations <archive.tar> <receipt-staging-dir> <target-modules.toml> <target-migration-plan.json> <target-evidence-dir> | restore-db-partial --isolated-target --trusted-archive --acknowledge <sha256> <archive.tar> <private-parent> <target-modules.toml> <missing-module>... | stage-restore <archive.tar> <private-parent> | restore-db --isolated-target --trusted-archive <archive.tar> <private-parent> | restore-local-storage <archive.tar> <private-parent> | verify-local-storage --writers-drained --archive-sha256 <sha256> <archive.tar> <existing-private-root> | pack <staging-dir> <archive.tar> | capture --writers-drained <storage-staging-dir> <archive.tar> | capture-due --writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <storage-staging-dir> | capture-due-local --writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <source-evidence-dir> | schedule-tick --external-writers-fenced --worker-id <uuid> <source-evidence-dir> | schedule-worker --external-writers-fenced --worker-id <uuid> --poll-seconds <seconds> <source-evidence-dir> | reconcile-writers --claim-id <uuid> --actor-id <uuid> --confirm-no-capture-running | capture-due-managed-local --external-writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <source-evidence-dir> | catalog-register --archive-sha256 <sha256> <archive.tar> (requires catalog-control feature) | vault-enroll --confirm | catalog-store --archive-sha256 <sha256> <archive.tar> | catalog-verify-copy --archive-sha256 <sha256> (Unix, catalog-control feature)"
        ),
    };
    writeln!(
        io::stdout().lock(),
        "{outcome}: PostgreSQL dump and {} Storage objects",
        manifest.objects.len()
    )?;
    Ok(())
}
