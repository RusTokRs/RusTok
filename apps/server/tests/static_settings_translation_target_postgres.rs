use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    time::Duration,
};

#[cfg(feature = "mod-translation")]
use rustok_api::{PortActor, PortContext};
use rustok_api::TenantLocale;
use rustok_migrations::Migrator;
use rustok_modules::translation::{
    StaticSettingsTranslationIdentity, StaticSettingsTranslationPrepareResult,
};
use rustok_modules::{
    ConflictFenceSet, ModuleCommandContext, ModuleSettingSpec, ModuleTransitionState,
    StaticLocalizedSettingApplyCommand, StaticSettingsLocalizationError,
    StaticSettingsLocalizationRegistry, StaticSettingsLocalizationService,
    StaticSettingsSourceLocaleAssignCommand, StaticSettingsSourceLocaleError,
    StaticSettingsSourceLocaleService, StaticTenantLifecycleStore,
    static_settings_translation_read::{
        StaticSettingsChangeReadRequest, StaticSettingsExactLocaleSnapshot,
        StaticSettingsTranslationReadService,
    },
};
#[cfg(feature = "mod-translation")]
use rustok_server::{
    modules::{ManifestManager, ManifestModuleSpec, ModulesManifest},
    static_settings_translation_target::StaticSettingsTranslationTargetProvider,
};
#[cfg(feature = "mod-translation")]
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_test_utils::{
    assert_postgres_url, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use rustok_translation_targets::{
    TranslationFieldPatch, TranslationPatchRequest, provider_support::field_hash,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const MODULE_SLUG: &str = "storefront";
const FIELD_ID: &str = "storefront.title";
#[cfg(feature = "mod-translation")]
const CURSOR_FIXTURE_CHILD_ENV: &str = "RUSTOK_SETTINGS_CURSOR_FIXTURE_CHILD";

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PostgreSQL admin access"]
async fn settings_translation_multi_replica_apply_replay_and_cursor_recovery_postgres() {
    #[cfg(feature = "mod-translation")]
    if std::env::var_os(CURSOR_FIXTURE_CHILD_ENV).is_none() {
        run_with_cursor_manifest()
            .unwrap_or_else(|error| panic!("Settings Translation cursor fixture failed: {error}"));
        return;
    }

    with_settings_postgres_database(
        "rustok_settings_translation_evidence",
        |replica_a, replica_b, recovery| async move {
            let tenant_id = Uuid::new_v4();
            let registry = settings_registry()?;
            seed_tenant(&replica_a, tenant_id).await?;
            seed_source_settings(&replica_a, tenant_id).await?;

            let source_locale_key = Uuid::new_v4();
            let source_locale = StaticSettingsSourceLocaleService::new(replica_a.clone())
                .assign_source_locale(
                    &registry,
                    StaticSettingsSourceLocaleAssignCommand {
                        tenant_id,
                        locale: "en".to_string(),
                        expected_owner_revision: 1,
                        context: command_context(tenant_id, source_locale_key),
                    },
                )
                .await?;
            if source_locale.locale != "en" || source_locale.base_projection_revision != 2 {
                return Err(format!(
                    "unexpected Settings source-locale receipt: {source_locale:?}"
                )
                .into());
            }

            let source_reader = StaticSettingsTranslationReadService::new(replica_a.clone());
            let source_changes = source_reader
                .read_changes(
                    &registry,
                    StaticSettingsChangeReadRequest {
                        tenant_id,
                        after_seq: None,
                        through_seq: None,
                        limit: 10,
                    },
                )
                .await?;
            let source_cursor = source_changes
                .through_seq
                .ok_or("Settings source change cursor is missing")?;
            if source_changes.changes.is_empty() || source_changes.next_after_seq.is_some() {
                return Err("Settings source change evidence was not fully drained".into());
            }

            let first_reader = StaticSettingsTranslationReadService::new(replica_a.clone());
            let second_reader = StaticSettingsTranslationReadService::new(replica_b.clone());
            let first_snapshot = first_reader
                .exact_locale_snapshot(tenant_id, &registry, "fr")
                .await?;
            let second_snapshot = second_reader
                .exact_locale_snapshot(tenant_id, &registry, "fr")
                .await?;
            assert_same_untranslated_snapshot(&first_snapshot, &second_snapshot)?;

            let identity = StaticSettingsTranslationIdentity::from_registry(&registry)?;
            let first_patch = patch_for_snapshot(&identity, &first_snapshot, "Bienvenue A", "a")?;
            let second_patch = patch_for_snapshot(&identity, &second_snapshot, "Bienvenue B", "b")?;
            let first_command = single_owner_command(
                &identity,
                &first_patch,
                &first_snapshot,
                command_context(tenant_id, Uuid::new_v4()),
            )?;
            let second_command = single_owner_command(
                &identity,
                &second_patch,
                &second_snapshot,
                command_context(tenant_id, Uuid::new_v4()),
            )?;

            let first_service = StaticSettingsLocalizationService::new(replica_a.clone());
            let second_service = StaticSettingsLocalizationService::new(replica_b.clone());
            let left = first_service.apply_exact(&registry, first_command.clone());
            let right = second_service.apply_exact(&registry, second_command.clone());
            let (left, right) = tokio::join!(left, right);

            let (winner_command, winner_record, loser_error) = match (left, right) {
                (Ok(record), Err(error)) => (first_command, record, error),
                (Err(error), Ok(record)) => (second_command, record, error),
                other => {
                    return Err(format!(
                        "exactly one concurrent Settings localized apply must win: {other:?}"
                    )
                    .into());
                }
            };
            if !matches!(
                loser_error,
                StaticSettingsLocalizationError::OwnerRevisionConflict { .. }
                    | StaticSettingsLocalizationError::OwnerOperationInProgress(_)
                    | StaticSettingsLocalizationError::TargetRevisionConflict { .. }
            ) {
                return Err(format!(
                    "concurrent Settings loser returned an unexpected error: {loser_error}"
                )
                .into());
            }
            if winner_record.target_revision != 1 || winner_record.owner_revision != 3 {
                return Err(format!(
                    "unexpected winning Settings revision receipt: {winner_record:?}"
                )
                .into());
            }

            let observer = StaticSettingsTranslationReadService::new(recovery.clone());
            let applied = observer
                .exact_locale_snapshot(tenant_id, &registry, "fr")
                .await?;
            let field = applied
                .fields
                .iter()
                .find(|field| field.field_id == FIELD_ID)
                .ok_or("recovered Settings field is missing")?;
            if field.exact_target_value.as_deref() != Some(winner_record.value.as_str())
                || field.target_revision != Some(1)
                || field.target_owner_revision != Some(3)
            {
                return Err(format!(
                    "fresh Settings replica did not recover the winning exact target: {field:?}"
                )
                .into());
            }

            let target_changes = observer
                .read_changes(
                    &registry,
                    StaticSettingsChangeReadRequest {
                        tenant_id,
                        after_seq: Some(source_cursor),
                        through_seq: None,
                        limit: 10,
                    },
                )
                .await?;
            let target_cursor = target_changes
                .through_seq
                .ok_or("Settings target change cursor is missing")?;
            if target_changes.changes.len() != 1
                || target_changes.changes[0].field_id.as_deref() != Some(FIELD_ID)
                || target_changes.changes[0].locale.as_deref() != Some("fr")
                || target_changes.changes[0].target_revision != Some(1)
                || target_changes.next_after_seq.is_some()
            {
                return Err(format!(
                    "unexpected bounded Settings target change page: {target_changes:?}"
                )
                .into());
            }

            let replay = StaticSettingsLocalizationService::new(recovery.clone())
                .apply_exact(&registry, winner_command)
                .await?;
            if replay != winner_record {
                return Err("fresh Settings replica did not replay the exact owner receipt".into());
            }

            let resumed = observer
                .read_changes(
                    &registry,
                    StaticSettingsChangeReadRequest {
                        tenant_id,
                        after_seq: Some(target_cursor),
                        through_seq: None,
                        limit: 10,
                    },
                )
                .await?;
            if !resumed.changes.is_empty() || resumed.next_after_seq.is_some() {
                return Err(format!(
                    "Settings change-cursor recovery redelivered committed work: {resumed:?}"
                )
                .into());
            }

            let recovered = observer
                .exact_locale_snapshot(tenant_id, &registry, "fr")
                .await?;
            let progress = recovered.progress();
            if recovered.source_locale != "en"
                || progress.source_units != 1
                || progress.exact_units != 1
                || progress.missing_units != 0
                || !progress.complete
                || progress.owner_change_seq != Some(target_cursor)
            {
                return Err(format!(
                    "recovered Settings exact progress is inconsistent: {progress:?}"
                )
                .into());
            }
            let revisions = identity.revisions_for_snapshot(&recovered)?;
            if revisions.target_revision.is_none() {
                return Err("neutral Settings target revision was not recovered".into());
            }

            #[cfg(feature = "mod-translation")]
            {
                let provider = StaticSettingsTranslationTargetProvider::new(recovery.clone());
                let context = PortContext::new(
                    tenant_id.to_string(),
                    PortActor::system(),
                    "en",
                    Uuid::new_v4().to_string(),
                )
                .with_deadline(Duration::from_secs(30));
                assert_change_cursor_replay(&provider, context).await?;
            }

            Ok(())
        },
    )
    .await
    .unwrap_or_else(|error| panic!("Settings Translation PostgreSQL evidence failed: {error}"));
}

#[cfg(feature = "mod-translation")]
fn run_with_cursor_manifest() -> TestResult<()> {
    use std::{fs, path::Path, process::Command};

    fn write_package(path: &Path, slug: &str, settings: &str) -> std::io::Result<()> {
        fs::create_dir_all(path)?;
        fs::write(
            path.join("rustok-module.toml"),
            format!(
                "[module]\nslug = \"{slug}\"\nname = \"{slug}\"\nversion = \"0.1.0\"\n\
                 ownership = \"first_party\"\ntrust_level = \"verified\"\n{settings}"
            ),
        )
    }

    let workspace = tempfile::tempdir()?;
    // The host discovers all built-ins; make their package contracts present,
    // but give localization metadata only to the fixture module.
    for module in ManifestManager::catalog_modules(&ModulesManifest::default())? {
        let path = module
            .path
            .ok_or_else(|| format!("{} has no package path", module.slug))?;
        write_package(&workspace.path().join(path), &module.slug, "")?;
    }
    let package_path = "fixture-storefront";
    write_package(
        &workspace.path().join(package_path),
        MODULE_SLUG,
        r#"
[settings.title]
type = "string"

[settings_localization]
localized_fields = { "storefront.title" = "title" }
"#,
    )?;

    let mut manifest = ModulesManifest::default();
    manifest.modules.insert(
        MODULE_SLUG.to_owned(),
        ManifestModuleSpec {
            source: "path".to_owned(),
            crate_name: "rustok-settings-cursor-fixture".to_owned(),
            path: Some(package_path.to_owned()),
            ..Default::default()
        },
    );
    let manifest_path = workspace.path().join("modules.toml");
    ManifestManager::save_to_path(&manifest_path, &manifest)?;

    // Keep the manifest override local to this test process.
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "settings_translation_multi_replica_apply_replay_and_cursor_recovery_postgres",
            "--nocapture",
        ])
        .env(CURSOR_FIXTURE_CHILD_ENV, "1")
        .env("RUSTOK_MODULES_MANIFEST", manifest_path)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "Settings cursor test exited with {}:\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(())
}

// This checks owner admission, rollback, claim cleanup and receipt replay. The
// separate lock-wait tests are still required to exercise concurrent staging.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PostgreSQL admin access"]
async fn locale_writes_reject_unresolved_checkpoint_and_release_claim_postgres() -> TestResult<()> {
    with_settings_postgres_database("rustok_settings_locale_fence", |db, _, _| async move {
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        let registry = settings_registry()?;
        for id in [tenant, other] {
            seed_tenant(&db, id).await?;
            seed_source_settings(&db, id).await?;
        }
        let checkpoint = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO module_transition_checkpoints \
             (operation_id, revision, module_slug, tenant_id, predecessor_digest, candidate_digest, state, security_epoch, fences, recovery_attempt_count, created_at, updated_at) \
             VALUES ($1, 1, $2, $3, NULL, 'candidate', $4, 1, $5, 0, clock_timestamp(), clock_timestamp())",
            vec![checkpoint.into(), MODULE_SLUG.into(), tenant.into(),
                serde_json::to_value(ModuleTransitionState::InterventionRequired { failure_reason: "recover".into() })?.into(),
                serde_json::to_value(ConflictFenceSet::new(vec![]))?.into()],
        )).await?;
        let source = StaticSettingsSourceLocaleService::new(db.clone());
        let blocked = StaticSettingsSourceLocaleAssignCommand {
            tenant_id: tenant, locale: "en".into(), expected_owner_revision: 1,
            context: command_context(tenant, Uuid::new_v4()),
        };
        assert!(matches!(source.assign_source_locale(&registry, blocked.clone()).await,
            Err(StaticSettingsSourceLocaleError::TransitionInProgress)));
        assert!(source.read_source_locale(tenant, &registry).await?.is_none());
        let owner = StaticTenantLifecycleStore::snapshot(&db, tenant, MODULE_SLUG).await?;
        assert_eq!(owner.revision, 1);
        assert!(owner.active_idempotency_key.is_none());
        // A different tenant does not overlap the tenant-scoped checkpoint.
        source.assign_source_locale(&registry, StaticSettingsSourceLocaleAssignCommand {
            tenant_id: other, locale: "en".into(), expected_owner_revision: 1,
            context: command_context(other, Uuid::new_v4()),
        }).await?;
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "DELETE FROM module_transition_checkpoints WHERE operation_id = $1", vec![checkpoint.into()])).await?;
        assert!(matches!(source.assign_source_locale(&registry, blocked.clone()).await,
            Err(StaticSettingsSourceLocaleError::OperationReceipt(error))
                if error.code == "modules.static_settings_source_locale_conflict"));
        let mut fresh = blocked;
        fresh.context.idempotency_key = Uuid::new_v4();
        source.assign_source_locale(&registry, fresh).await?;

        // A platform first-install checkpoint blocks localized writes as well.
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO module_transition_checkpoints \
             (operation_id, revision, module_slug, tenant_id, predecessor_digest, candidate_digest, state, security_epoch, fences, recovery_attempt_count, created_at, updated_at) \
             VALUES ($1, 1, $2, NULL, NULL, 'candidate', $3, 1, $4, 0, clock_timestamp(), clock_timestamp())",
            vec![checkpoint.into(), MODULE_SLUG.into(), serde_json::to_value(ModuleTransitionState::Fenced)?.into(),
                serde_json::to_value(ConflictFenceSet::new(vec![]))?.into()])).await?;
        let localized = StaticSettingsLocalizationService::new(db.clone());
        let blocked_target = StaticLocalizedSettingApplyCommand {
            tenant_id: tenant, field_id: FIELD_ID.into(), locale: "fr".into(), value: "Bienvenue".into(),
            expected_owner_revision: 2, expected_target_revision: 0,
            context: command_context(tenant, Uuid::new_v4()),
        };
        assert!(matches!(localized.apply_exact(&registry, blocked_target.clone()).await,
            Err(StaticSettingsLocalizationError::TransitionInProgress)));
        assert!(localized.read_exact(tenant, &registry, FIELD_ID, "fr").await?.is_none());
        let owner = StaticTenantLifecycleStore::snapshot(&db, tenant, MODULE_SLUG).await?;
        assert_eq!(owner.revision, 2);
        assert!(owner.active_idempotency_key.is_none());
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "DELETE FROM module_transition_checkpoints WHERE operation_id = $1", vec![checkpoint.into()])).await?;
        assert!(matches!(localized.apply_exact(&registry, blocked_target.clone()).await,
            Err(StaticSettingsLocalizationError::OperationReceipt(error))
                if error.code == "modules.static_settings_localization_conflict"));
        let mut fresh_target = blocked_target;
        fresh_target.context.idempotency_key = Uuid::new_v4();
        assert_eq!(localized.apply_exact(&registry, fresh_target).await?.target_revision, 1);
        Ok(())
    }).await
}

fn settings_registry() -> TestResult<StaticSettingsLocalizationRegistry> {
    Ok(StaticSettingsLocalizationRegistry::new(
        MODULE_SLUG,
        HashMap::from([(
            "title".to_string(),
            ModuleSettingSpec {
                value_type: "string".to_string(),
                ..Default::default()
            },
        )]),
        BTreeMap::from([(FIELD_ID.to_string(), "title".to_string())]),
        BTreeSet::new(),
    )?)
}

async fn seed_tenant(database: &DatabaseConnection, tenant_id: Uuid) -> TestResult<()> {
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)",
            vec![
                tenant_id.into(),
                "Settings translation evidence".into(),
                format!("settings-translation-{}", tenant_id.simple()).into(),
            ],
        ))
        .await?;
    Ok(())
}

async fn seed_source_settings(database: &DatabaseConnection, tenant_id: Uuid) -> TestResult<()> {
    let idempotency_key = Uuid::new_v4();
    StaticTenantLifecycleStore::claim_for_test(
        database,
        tenant_id,
        MODULE_SLUG,
        0,
        idempotency_key,
    )
    .await?;

    let write_result = database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings) \
             VALUES ($1, $2, $3, TRUE, $4)",
            vec![
                Uuid::new_v4().into(),
                tenant_id.into(),
                MODULE_SLUG.into(),
                serde_json::json!({"title": "Welcome"}).into(),
            ],
        ))
        .await;
    if let Err(error) = write_result {
        drop(
            StaticTenantLifecycleStore::release_for_test(
                database,
                tenant_id,
                MODULE_SLUG,
                idempotency_key,
            )
            .await,
        );
        return Err(error.into());
    }

    let revision = StaticTenantLifecycleStore::advance_for_test(
        database,
        tenant_id,
        MODULE_SLUG,
        0,
        idempotency_key,
    )
    .await?;
    StaticTenantLifecycleStore::release_for_test(database, tenant_id, MODULE_SLUG, idempotency_key)
        .await?;
    if revision != 1 {
        return Err(format!("unexpected seeded Settings owner revision: {revision}").into());
    }
    Ok(())
}

fn assert_same_untranslated_snapshot(
    first: &StaticSettingsExactLocaleSnapshot,
    second: &StaticSettingsExactLocaleSnapshot,
) -> TestResult<()> {
    if first != second
        || first.source_locale != "en"
        || first.target_locale != "fr"
        || first.owner_revision != 2
        || first.fields.len() != 1
        || first.fields[0].field_id != FIELD_ID
        || first.fields[0].source_value != "Welcome"
        || first.fields[0].exact_target_value.is_some()
        || first.fields[0].target_revision.is_some()
    {
        return Err(format!(
            "independent Settings replicas did not read the same untranslated snapshot: first={first:?}, second={second:?}"
        )
        .into());
    }
    Ok(())
}

fn patch_for_snapshot(
    identity: &StaticSettingsTranslationIdentity,
    snapshot: &StaticSettingsExactLocaleSnapshot,
    value: &str,
    suffix: &str,
) -> TestResult<TranslationPatchRequest> {
    let revisions = identity.revisions_for_snapshot(snapshot)?;
    let field = snapshot
        .fields
        .first()
        .ok_or("Settings source field is missing")?;
    Ok(TranslationPatchRequest {
        identity: identity.resource().clone(),
        source_locale: TenantLocale::new(snapshot.source_locale.clone())?,
        target_locale: TenantLocale::new(snapshot.target_locale.clone())?,
        expected_resource_revision: revisions.resource_revision,
        expected_source_revision: revisions.source_revision,
        expected_target_revision: revisions.target_revision,
        fields: vec![TranslationFieldPatch {
            key: rustok_translation_targets::FieldKey::new(field.field_id.clone())?,
            value: value.to_string(),
            expected_source_hash: field_hash(&field.source_value),
        }],
        proposal_id: format!("settings-postgres-proposal-{suffix}"),
        approval_receipt_id: format!("settings-postgres-approval-{suffix}"),
    })
}

fn single_owner_command(
    identity: &StaticSettingsTranslationIdentity,
    patch: &TranslationPatchRequest,
    snapshot: &StaticSettingsExactLocaleSnapshot,
    context: ModuleCommandContext,
) -> TestResult<rustok_modules::StaticLocalizedSettingApplyCommand> {
    let plan = match identity.prepare_apply_plan(patch, snapshot, &context)? {
        StaticSettingsTranslationPrepareResult::Ready(plan) => plan,
        StaticSettingsTranslationPrepareResult::Rejected(validation) => {
            return Err(format!("Settings neutral apply plan was rejected: {validation:?}").into());
        }
    };
    if plan.commands.len() != 1 || plan.final_owner_revision != snapshot.owner_revision + 1 {
        return Err(format!("unexpected Settings owner apply plan: {plan:?}").into());
    }
    plan.commands
        .into_iter()
        .next()
        .ok_or_else(|| "Settings owner apply command is missing".into())
}

fn command_context(tenant_id: Uuid, idempotency_key: Uuid) -> ModuleCommandContext {
    ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        tenant_id: Some(tenant_id),
        trace_id: Uuid::new_v4().to_string(),
        correlation_id: Uuid::new_v4(),
        idempotency_key,
    }
}

async fn with_settings_postgres_database<T, F, Fut>(prefix: &str, test: F) -> TestResult<T>
where
    F: FnOnce(DatabaseConnection, DatabaseConnection, DatabaseConnection) -> Fut,
    Fut: Future<Output = TestResult<T>>,
{
    let admin_url = std::env::var(ADMIN_URL_ENV)
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".to_string());
    assert_postgres_url(&admin_url);

    let database_name = unique_postgres_database_name(prefix);
    let target_url = postgres_database_url(&admin_url, &database_name);
    let admin = connect_postgres(&admin_url)
        .await
        .map_err(|error| format!("PostgreSQL admin database must be reachable: {error}"))?;
    drop_postgres_database_if_exists(&admin, &database_name).await?;
    create_postgres_database(&admin, &database_name).await?;

    let test_result = async {
        let replica_a = connect_postgres(&target_url).await?;
        Migrator::up(&replica_a, None).await?;
        let replica_b = connect_postgres(&target_url).await?;
        let recovery = connect_postgres(&target_url).await?;
        let result = test(replica_a.clone(), replica_b.clone(), recovery.clone()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        replica_a.close().await?;
        replica_b.close().await?;
        recovery.close().await?;
        result
    }
    .await;

    drop_postgres_database_if_exists(&admin, &database_name).await?;
    admin.close().await?;
    test_result
}
