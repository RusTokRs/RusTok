#![allow(unused_imports)]

use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait, Value,
};
use semver::Version;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::fixtures::*;
use super::*;
use crate::build::{
    ModuleBuildAuthoring, ModuleBuildComponentInterface, ModuleBuildDependencyPolicy,
    ModuleBuildEvidence, ModuleBuildLimits, ModuleBuildMetrics, ModuleBuildNetworkPolicy,
    ModuleBuildNextAction, ModuleBuildOutcome, ModuleBuildPublicationReceipt, ModuleBuildRequest,
    ModuleBuildResult, ModuleBuildScenario, ModuleBuildSignatureAuthority, ModuleBuildSource,
    ModuleBuildToolchain, ModuleBuildValidationOutcome, ModuleBuildValidationProfile,
    ModuleBuildValidationResult, ModuleBuildWitContract,
};
use crate::installation::{ArtifactVerificationEvidence, OciArtifactReference};
use crate::{
    ArtifactBlobStore, ArtifactModuleKind, ArtifactPayloadKind, ArtifactReleaseRef,
    ControlPlaneInfrastructure, InMemoryArtifactBlobStore, MODULE_BUILD_COMPONENT_TARGET,
    MODULE_BUILD_PROTOCOL_VERSION, MODULE_BUILD_RUNTIME_ABI, MODULE_BUILD_WIT_VERSION,
    MODULE_BUILD_WIT_WORLD, ModuleArtifactDescriptor, ModuleCommandContext,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceArtifactRelease, ModuleMarketplaceEntry,
    ModuleMarketplaceEvidenceKind, ModuleMarketplaceEvidenceReference, TrustEvidenceKind,
    TrustEvidenceReference,
};

#[test]
fn publish_request_authorization_is_derived_from_durable_owner_facts() {
    let publisher = serde_json::json!({ "kind": "user", "id": "publisher" });
    let owner = serde_json::json!({ "kind": "user", "id": "owner" });
    let unrelated = serde_json::json!({ "kind": "user", "id": "unrelated" });
    let worker = serde_json::json!({ "kind": "service", "id": "worker" });

    // No first-comer namespace claim: an unowned slug can only be
    // bootstrapped by a module manager, because the first published release
    // durably binds its publisher as the slug owner.
    assert!(!governance_actor_can_create_publish_request(
        None, &publisher, false,
    ));
    assert!(!governance_actor_can_create_publish_request(
        None, &worker, false,
    ));
    assert!(governance_actor_can_create_publish_request(
        None, &publisher, true,
    ));
    assert!(governance_actor_can_create_publish_request(
        Some(&owner),
        &owner,
        false,
    ));
    assert!(!governance_actor_can_create_publish_request(
        Some(&owner),
        &publisher,
        false,
    ));
    assert!(governance_actor_can_create_publish_request(
        Some(&owner),
        &unrelated,
        true,
    ));

    assert!(governance_actor_can_manage_request_principals(
        &publisher,
        Some(&publisher),
        None,
        &publisher,
        false,
    ));
    assert!(!governance_actor_can_manage_request_principals(
        &publisher,
        Some(&publisher),
        Some(&owner),
        &publisher,
        false,
    ));
    assert!(governance_actor_can_manage_request_principals(
        &publisher,
        Some(&publisher),
        Some(&owner),
        &owner,
        false,
    ));
    assert!(governance_actor_can_manage_request_principals(
        &publisher,
        Some(&publisher),
        Some(&owner),
        &unrelated,
        true,
    ));
    assert!(governance_actor_can_manage_release(
        &publisher, None, &publisher, false,
    ));
    assert!(governance_actor_can_manage_release(
        &publisher,
        Some(&owner),
        &owner,
        false,
    ));
    assert!(!governance_actor_can_manage_release(
        &publisher,
        Some(&owner),
        &unrelated,
        false,
    ));
    assert!(governance_actor_can_transfer_owner(&owner, &owner, false));
    assert!(!governance_actor_can_transfer_owner(
        &owner, &unrelated, false
    ));
    assert!(governance_actor_can_transfer_owner(
        &owner, &unrelated, true
    ));
}

#[tokio::test]
async fn owner_rejects_unprivileged_publish_request_creation_before_writing() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE registry_module_owners (\
                    slug TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, owner_principal TEXT NOT NULL, \
                    bound_by_principal TEXT NOT NULL, bound_at TEXT NOT NULL, updated_at TEXT NOT NULL\
                 )"
                .to_string(),
            ))
            .await
            .expect("owner schema");
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO registry_module_owners \
                 (slug, owner_principal, bound_by_principal, bound_at, updated_at) VALUES \
                 ('sample_module', '{\"kind\":\"user\",\"id\":\"owner\"}', \
                  '{\"kind\":\"user\",\"id\":\"operator\"}', datetime('now'), datetime('now'))"
                .to_string(),
        ))
        .await
        .expect("owner fixture");
    let service = SeaOrmModuleGovernanceService::new(database);
    assert_eq!(
        service
            .create_publish_request(publish_request_create_command())
            .await,
        Err(ModuleGovernanceError::PublishRequestCreationUnauthorized)
    );
}

#[tokio::test]
async fn unowned_slug_publish_request_creation_requires_module_manager() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE registry_module_owners (\
                    slug TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, owner_principal TEXT NOT NULL, \
                    bound_by_principal TEXT NOT NULL, bound_at TEXT NOT NULL, updated_at TEXT NOT NULL\
                 )"
                .to_string(),
            ))
            .await
            .expect("owner schema");
    // `registry_module_owners` is empty: without the manager capability the
    // fixture actor must not be able to open the namespace by first-comer
    // claim, and the rejection happens before any request row is written.
    let service = SeaOrmModuleGovernanceService::new(database);
    assert_eq!(
        service
            .create_publish_request(publish_request_create_command())
            .await,
        Err(ModuleGovernanceError::PublishRequestCreationUnauthorized)
    );
}

async fn seed_status_projection_fixture(database: &DatabaseConnection, owner_id: Uuid) -> String {
    let owner = serde_json::json!({
        "kind": "user",
        "user_id": owner_id,
        "subject": format!("user:{owner_id}"),
        "display_label": format!("user:{owner_id}")
    })
    .to_string();
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL, artifact_origin TEXT NOT NULL,\
                requested_by_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                approved_by_principal TEXT NULL, rejected_by_principal TEXT NULL, rejection_reason TEXT NULL,\
                changes_requested_by_principal TEXT NULL, changes_requested_reason TEXT NULL,\
                changes_requested_reason_code TEXT NULL, changes_requested_at TEXT NULL,\
                held_by_principal TEXT NULL, held_reason TEXT NULL, held_reason_code TEXT NULL,\
                held_at TEXT NULL, held_from_status TEXT NULL, validation_warnings TEXT NOT NULL,\
                validation_errors TEXT NOT NULL, validated_at TEXT NULL, approved_at TEXT NULL,\
                artifact_storage_key TEXT NULL, artifact_checksum_sha256 TEXT NULL,\
                artifact_size INTEGER NULL, artifact_content_type TEXT NULL,\
                submitted_at TEXT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, published_at TEXT NULL\
             )",
        "CREATE TABLE registry_module_owners (\
                slug TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, owner_principal TEXT NOT NULL, bound_by_principal TEXT NOT NULL,\
                bound_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, stage_key TEXT NOT NULL, status TEXT NOT NULL,\
                detail TEXT NOT NULL, attempt_number INTEGER NOT NULL, updated_at TEXT NOT NULL,\
                started_at TEXT NULL, finished_at TEXT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_validation_jobs (id TEXT PRIMARY KEY, request_id TEXT NOT NULL)",
        "CREATE TABLE registry_publish_external_staging (request_id TEXT NOT NULL, expected_revision BIGINT NOT NULL, artifact_digest TEXT NOT NULL, artifact_registry TEXT, artifact_repository TEXT, artifact_manifest_digest TEXT, payload_digest TEXT, descriptor_digest TEXT, source_evidence_kind TEXT, source_reference TEXT, source_digest TEXT, provenance_reference TEXT, provenance_digest TEXT, provenance_policy_revision TEXT)",
        "CREATE TABLE registry_publish_artifact_operations (\
                operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL,\
                expected_revision INTEGER NOT NULL, actor_id TEXT NOT NULL, trace_id TEXT NOT NULL,\
                correlation_id TEXT NOT NULL, actor_principal TEXT NOT NULL, actor_can_manage_modules INTEGER NOT NULL,\
                checksum_sha256 TEXT NOT NULL, artifact_size INTEGER NOT NULL, content_type TEXT NOT NULL,\
                artifact_storage_key TEXT NOT NULL, previous_storage_key TEXT NULL,\
                reuploaded_after_changes_requested INTEGER NOT NULL, committed_at TEXT NOT NULL,\
                UNIQUE (request_id, idempotency_key)\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema");
    }
    database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO registry_publish_requests (\
                    id, slug, version, status, artifact_origin, requested_by_principal, publisher_principal,\
                    validation_warnings, validation_errors, validated_at, created_at, updated_at\
                 ) VALUES (?, ?, '1.0.0', 'approved', 'external_prebuilt', ?, ?, '[]', '[]', ?, ?, ?)"
                    .to_string(),
                vec![
                    "request-1".into(),
                    "sample_module".into(),
                    owner.clone().into(),
                    owner.clone().into(),
                    "2026-08-08T00:00:00Z".into(),
                    "2026-08-08T00:00:00Z".into(),
                    "2026-08-08T00:00:00Z".into(),
                ],
            ))
            .await
            .expect("request fixture");
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO registry_module_owners (\
                    slug, owner_principal, bound_by_principal, bound_at, updated_at\
                 ) VALUES (?, ?, ?, ?, ?)"
                .to_string(),
            vec![
                "sample_module".into(),
                owner.clone().into(),
                owner.clone().into(),
                "2026-08-08T00:00:00Z".into(),
                "2026-08-08T00:00:00Z".into(),
            ],
        ))
        .await
        .expect("owner fixture");
    database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO registry_validation_stages (\
                    id, request_id, stage_key, status, detail, attempt_number, updated_at, created_at\
                 ) VALUES (?, ?, 'security_policy_review', 'failed', ?, 1, ?, ?)"
                    .to_string(),
                vec![
                    "stage-1".into(),
                    "request-1".into(),
                    "Manual review found a policy gap.".into(),
                    "2026-08-08T00:00:00Z".into(),
                    "2026-08-08T00:00:00Z".into(),
                ],
            ))
            .await
            .expect("stage fixture");

    ensure_publication_stage_witness_fixture_schema(database).await;
    owner
}

#[tokio::test]
async fn registry_projections_keep_owner_request_and_stage_on_one_committed_snapshot() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let url = format!("sqlite://{}?mode=rwc", file.path().display());
    let connect = |url: String| async move {
        let mut options = sea_orm::ConnectOptions::new(url);
        options.max_connections(1);
        Database::connect(options).await.unwrap()
    };
    let reader = connect(url.clone()).await;
    reader
        .execute_unprepared("PRAGMA journal_mode=WAL")
        .await
        .unwrap();
    let writer = connect(url).await;
    let owner_id = Uuid::new_v4();
    let owner = seed_status_projection_fixture(&writer, owner_id).await;
    // The lifecycle reader queries these release tables even with no release.
    writer.execute_unprepared("CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL, publisher_principal TEXT NOT NULL, checksum_sha256 TEXT, published_at TEXT NOT NULL, yanked_reason TEXT, yanked_by_principal TEXT, yanked_at TEXT); CREATE TABLE registry_release_authority_revisions (slug TEXT NOT NULL, version TEXT NOT NULL, revision INTEGER NOT NULL)").await.unwrap();
    let actor = ModuleGovernanceActorContext {
        principal: serde_json::from_str(&owner).unwrap(),
        can_manage_modules: false,
    };
    let tx = crate::backend::begin_snapshot_transaction(&reader)
        .await
        .unwrap();
    let old = SeaOrmModuleGovernanceService::publish_request_status_snapshot_on(
        &tx,
        "request-1",
        Some(&actor),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(old.request.revision, 1);
    assert!(old.authorization.can_manage);
    assert_eq!(old.validation_stages[0].status, "failed");

    let mutation = writer.begin().await.unwrap();
    let new_owner_id = Uuid::new_v4();
    let new_owner = serde_json::json!({"kind": "user", "user_id": new_owner_id, "subject": format!("user:{new_owner_id}"), "display_label": format!("user:{new_owner_id}")}).to_string();
    mutation.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE registry_module_owners SET revision=2, owner_principal=? WHERE slug='sample_module'",
        [new_owner.into()]
    )).await.unwrap();
    mutation.execute_unprepared("UPDATE registry_publish_requests SET revision=2 WHERE id='request-1'; UPDATE registry_validation_stages SET status='passed' WHERE id='stage-1'").await.unwrap();
    mutation.commit().await.unwrap();

    let same = SeaOrmModuleGovernanceService::publish_request_status_snapshot_on(
        &tx,
        "request-1",
        Some(&actor),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(same, old);
    let lifecycle = SeaOrmModuleGovernanceService::lifecycle_snapshot_on(&tx, "sample_module")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lifecycle.owner_binding.unwrap().revision, 1);
    assert_eq!(lifecycle.latest_request.unwrap().revision, 1);
    assert_eq!(lifecycle.validation_stages[0].status, "failed");
    tx.commit().await.unwrap();

    let service = SeaOrmModuleGovernanceService::new(reader);
    let fresh = service
        .publish_request_status_snapshot("request-1", Some(&actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fresh.request.revision, 2);
    assert!(!fresh.authorization.can_manage);
    assert_eq!(
        fresh.validation_stages[0].status, "blocked",
        "unproven pass cannot authorize approval"
    );
    let lifecycle = service
        .lifecycle_snapshot("sample_module")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lifecycle.owner_binding.unwrap().revision, 2);
    assert_eq!(lifecycle.latest_request.unwrap().revision, 2);
    assert_eq!(lifecycle.validation_stages[0].status, "blocked");
    for invalid in ["", " request-1", "request-1 "] {
        assert!(matches!(
            service
                .publish_request_status_snapshot(invalid, Some(&actor))
                .await,
            Err(ModuleGovernanceError::InvalidPublishRequestStatusQuery)
        ));
    }
}

#[tokio::test]
async fn marketplace_lifecycle_limits_private_request_history_and_release_actions_to_current_authority()
 {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let owner_id = Uuid::new_v4();
    let owner = seed_status_projection_fixture(&database, owner_id).await;
    database.execute_unprepared("CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL, publisher_principal TEXT NOT NULL, checksum_sha256 TEXT, published_at TEXT NOT NULL, yanked_reason TEXT, yanked_by_principal TEXT, yanked_at TEXT); CREATE TABLE registry_release_authority_revisions (slug TEXT NOT NULL, version TEXT NOT NULL, revision INTEGER NOT NULL)").await.unwrap();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_module_releases (id,slug,version,status,publisher_principal,published_at) VALUES ('release','sample_module','0.9.0','active',?,'2026-08-08T00:00:00Z')",
        [owner.clone().into()]
    )).await.unwrap();
    database
        .execute_unprepared(
            "INSERT INTO registry_release_authority_revisions VALUES ('sample_module','0.9.0',1)",
        )
        .await
        .unwrap();
    for (id, request) in [("event-1", "request-1"), ("event-foreign", "request-other")] {
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO registry_governance_events (id,slug,request_id,event_type,actor_principal,details,created_at) VALUES (?,'sample_module',?,'request_created',?,'{}','2026-08-08T00:00:00Z')",
            [id.into(), request.into(), owner.clone().into()]
        )).await.unwrap();
    }
    let owner_actor = ModuleGovernanceActorContext {
        principal: serde_json::from_str(&owner).unwrap(),
        can_manage_modules: false,
    };
    let other_id = Uuid::new_v4();
    let other_actor = ModuleGovernanceActorContext {
        principal: serde_json::json!({"kind":"user","user_id":other_id,"subject":format!("user:{other_id}"),"display_label":format!("user:{other_id}")}),
        can_manage_modules: false,
    };
    let worker = ModuleGovernanceActorContext {
        principal: serde_json::json!({"kind":"runner","subject":"remote-runner:test"}),
        can_manage_modules: true,
    };
    let tx = crate::backend::begin_snapshot_transaction(&database)
        .await
        .unwrap();
    assert!(
        SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
            &tx,
            "sample_module",
            &other_actor
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(
        SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
            &tx,
            "sample_module",
            &worker
        )
        .await
        .unwrap()
        .is_none()
    );
    let bound = SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
        &tx,
        "sample_module",
        &owner_actor,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(bound.owner_binding.is_some());
    assert!(bound.latest_request.is_some());
    assert_eq!(bound.recent_events.len(), 2);
    assert!(
        !bound.governance_actions.iter().any(|a| a.key == "approve"),
        "publisher cannot approve own request"
    );
    assert!(
        bound
            .governance_actions
            .iter()
            .any(|a| a.key == "owner_transfer")
    );
    let manager = ModuleGovernanceActorContext {
        can_manage_modules: true,
        ..other_actor.clone()
    };
    let managed = SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
        &tx,
        "sample_module",
        &manager,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        managed
            .governance_actions
            .iter()
            .any(|a| a.key == "approve")
    );
    tx.commit().await.unwrap();

    // Former publisher retains exact release management, not request or
    // namespace history. This must hold even when the requester was the publisher.
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE registry_module_owners SET revision=2, owner_principal=? WHERE slug='sample_module'",
        [other_actor.principal.to_string().into()]
    )).await.unwrap();
    let tx = crate::backend::begin_snapshot_transaction(&database)
        .await
        .unwrap();
    let former = SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
        &tx,
        "sample_module",
        &owner_actor,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(former.owner_binding.is_none() && former.latest_request.is_none());
    assert!(
        former.recent_events.is_empty()
            && former.validation_stages.is_empty()
            && former.follow_up_gates.is_empty()
    );
    assert_eq!(former.latest_release.unwrap().version, "0.9.0");
    assert_eq!(
        former
            .governance_actions
            .iter()
            .map(|a| a.key.as_str())
            .collect::<Vec<_>>(),
        vec!["yank"]
    );
    tx.commit().await.unwrap();

    // Before an owner binding exists, a request principal receives only the
    // exact admitted request history, not other requests under that slug.
    database.execute_unprepared("DELETE FROM registry_module_owners; DELETE FROM registry_module_releases; DELETE FROM registry_release_authority_revisions").await.unwrap();
    let tx = crate::backend::begin_snapshot_transaction(&database)
        .await
        .unwrap();
    let unbound = SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
        &tx,
        "sample_module",
        &owner_actor,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unbound.latest_request.unwrap().id, "request-1");
    assert_eq!(
        unbound
            .recent_events
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-1"]
    );
    assert!(
        unbound.governance_actions.is_empty(),
        "requester cannot self-review or transfer an absent binding"
    );
    assert!(
        SeaOrmModuleGovernanceService::lifecycle_snapshot_for_actor_on(
            &tx,
            "sample_module",
            &other_actor
        )
        .await
        .unwrap()
        .is_none()
    );
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn request_follow_up_projection_is_request_scoped_and_actor_filtered() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    let owner_id = Uuid::new_v4();
    let owner = seed_status_projection_fixture(&database, owner_id).await;
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let owner_actor = ModuleGovernanceActorContext {
        principal: serde_json::from_str(&owner).expect("owner principal"),
        can_manage_modules: false,
    };
    let status = service
        .publish_request_status_snapshot("request-1", Some(&owner_actor))
        .await
        .expect("owner status projection")
        .expect("request status projection");
    assert_eq!(status.request.slug, "sample_module");
    assert_eq!(status.request.version, "1.0.0");
    assert!(status.accepted);
    assert!(status.authorization.can_manage);
    assert!(status.authorization.can_review);
    assert!(status.approval_override_required);
    assert_eq!(
        status.next_action,
        Some(ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt)
    );
    assert_eq!(
        status.approval_override_reason_codes,
        REGISTRY_APPROVE_OVERRIDE_REASON_CODES
            .iter()
            .map(|value| (*value).to_string())
            .collect::<Vec<_>>()
    );
    assert!(
        status
            .approval_override_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("security_policy_review (failed)"))
    );
    assert_eq!(status.validation_stages.len(), 1);
    assert_eq!(status.validation_stages[0].key, "security_policy_review");
    assert_eq!(status.validation_stages[0].status, "failed");
    assert_eq!(status.validation_stages[0].execution_mode, "owner_evidence");
    assert!(!status.validation_stages[0].runnable);
    assert!(
        status.validation_stages[0]
            .allowed_terminal_reason_codes
            .is_empty()
    );
    assert_eq!(
        status
            .governance_actions
            .iter()
            .map(|action| action.key.as_str())
            .collect::<Vec<_>>(),
        vec!["request_changes", "hold", "reject"]
    );

    let reviewer = ModuleGovernanceActorContext {
        principal: serde_json::json!({
            "kind": "user",
            "user_id": Uuid::new_v4(),
            "subject": "user:independent-reviewer",
        }),
        can_manage_modules: true,
    };
    let reviewer_status = service
        .publish_request_status_snapshot("request-1", Some(&reviewer))
        .await
        .unwrap()
        .unwrap();
    assert!(
        reviewer_status
            .governance_actions
            .iter()
            .any(|action| action.key == "approve")
    );
    database
        .execute_unprepared(
            "UPDATE registry_validation_stages SET status='passed' WHERE id='stage-1'",
        )
        .await
        .unwrap();
    let unproven = service
        .publish_request_status_snapshot("request-1", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unproven.validation_stages[0].status, "blocked");
    assert!(unproven.approval_override_required);
    database
        .execute_unprepared(
            "UPDATE registry_validation_stages SET status='failed' WHERE id='stage-1'",
        )
        .await
        .unwrap();
    let anonymous = service
        .publish_request_status_snapshot("request-1", None)
        .await
        .expect("anonymous status projection")
        .expect("request status projection");
    assert!(!anonymous.authorization.can_manage);
    assert!(!anonymous.authorization.can_review);
    assert!(anonymous.governance_actions.is_empty());

    let unrelated_actor = ModuleGovernanceActorContext {
        principal: serde_json::json!({
            "kind": "user",
            "user_id": Uuid::new_v4(),
            "subject": "user:other",
            "display_label": "user:other"
        }),
        can_manage_modules: false,
    };
    let denied = service
        .publish_request_status_snapshot("request-1", Some(&unrelated_actor))
        .await
        .expect("denied projection")
        .expect("request projection");
    assert!(!denied.authorization.can_manage);
    assert!(!denied.authorization.can_review);
    assert!(denied.governance_actions.is_empty());

    database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "UPDATE registry_publish_requests SET status = 'draft', artifact_storage_key = NULL, \
                 artifact_checksum_sha256 = NULL, artifact_size = NULL, artifact_content_type = NULL \
                 WHERE id = 'request-1'"
                    .to_string(),
            ))
            .await
            .expect("draft fixture");
    let checksum = "a".repeat(64);
    let upload = ModulePublishArtifactAttachCommand {
        request_id: "request-1".to_string(),
        expected_revision: 1,
        context: ModuleCommandContext {
            actor_id: owner_id,
            tenant_id: None,
            trace_id: "test:publish-artifact-upload".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        actor_principal: owner_actor.principal.clone(),
        actor_can_manage_modules: false,
        checksum_sha256: checksum.clone(),
        artifact_size: 7,
        content_type: "application/wasm".to_string(),
    };
    let mut stale_upload = upload.clone();
    stale_upload.expected_revision = 2;
    assert_eq!(
        service.prepare_publish_artifact_upload(&stale_upload).await,
        Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: 2,
            current: 1,
        })
    );
    let slot = service
        .prepare_publish_artifact_upload(&upload)
        .await
        .expect("owner upload slot");
    assert!(!slot.artifact_already_attached);
    assert_eq!(
        slot.artifact_storage_key,
        format!("registry-publish-artifact/objects/platform/sha256/aa/aa/{checksum}")
    );
    let attached = service
        .attach_publish_artifact(upload.clone())
        .await
        .expect("attach publish artifact");
    assert_eq!(attached.artifact_storage_key, slot.artifact_storage_key);
    assert_eq!(attached.attachment_revision, 2);
    assert_eq!(
        service
            .publish_request_status_snapshot("request-1", Some(&owner_actor))
            .await
            .unwrap()
            .unwrap()
            .attachment_revision,
        Some(2)
    );
    assert_eq!(attached.previous_storage_key, None);
    assert!(!attached.reuploaded_after_changes_requested);
    assert_eq!(
        service
            .attach_publish_artifact(upload.clone())
            .await
            .expect("exact attach replay"),
        attached
    );
    let mut changed_attach_replay = upload.clone();
    changed_attach_replay.context.trace_id = "test:changed-artifact-trace".to_string();
    changed_attach_replay.context.correlation_id = Uuid::new_v4();
    assert_eq!(
        service
            .attach_publish_artifact(changed_attach_replay)
            .await
            .expect("changed observability context replays attach"),
        attached
    );

    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE registry_publish_requests SET status = 'submitted', artifact_storage_key = ?, \
                 artifact_checksum_sha256 = ?, artifact_size = ?, artifact_content_type = ? \
                 WHERE id = 'request-1'"
                .to_string(),
            vec![
                slot.artifact_storage_key.clone().into(),
                checksum.clone().into(),
                7_i64.into(),
                "application/wasm".into(),
            ],
        ))
        .await
        .expect("attached fixture");
    let replay = service
        .prepare_publish_artifact_upload(&upload)
        .await
        .expect("idempotent upload slot");
    assert!(replay.artifact_already_attached);
    assert_eq!(replay.artifact_storage_key, slot.artifact_storage_key);

    let mut mismatch = upload.clone();
    mismatch.checksum_sha256 = "b".repeat(64);
    assert_eq!(
        service.prepare_publish_artifact_upload(&mismatch).await,
        Err(ModuleGovernanceError::PublishRequestArtifactIdempotencyConflict)
    );
    // Same bytes, new explicitly reviewed attachment generation. A slot
    // cannot authorize settlement after the durable owner binding changes.
    let mut reupload = upload.clone();
    reupload.expected_revision = 3;
    reupload.context.idempotency_key = Uuid::new_v4();
    let other_principal = unrelated_actor.principal.to_string();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE registry_publish_requests SET status='changes_requested', revision=3, requested_by_principal=?, publisher_principal=? WHERE id='request-1'",
        [other_principal.clone().into(), other_principal.clone().into()]
    )).await.unwrap();
    let fresh_slot = service
        .prepare_publish_artifact_upload(&reupload)
        .await
        .unwrap();
    assert!(
        fresh_slot.artifact_already_attached,
        "same physical object is read-only"
    );
    assert_eq!(
        service
            .attach_publish_artifact(upload.clone())
            .await
            .unwrap(),
        attached,
        "old receipt remains the current attachment until replaced"
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE registry_module_owners SET owner_principal=? WHERE slug='sample_module'",
            [other_principal.into()],
        ))
        .await
        .unwrap();
    assert_eq!(
        service.attach_publish_artifact(reupload.clone()).await,
        Err(ModuleGovernanceError::PublishRequestArtifactUploadUnauthorized)
    );
    assert_eq!(
        service.attach_publish_artifact(upload.clone()).await,
        Err(ModuleGovernanceError::PublishRequestArtifactUploadUnauthorized)
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE registry_module_owners SET owner_principal=? WHERE slug='sample_module'",
            [owner.clone().into()],
        ))
        .await
        .unwrap();
    let replacement = service
        .attach_publish_artifact(reupload.clone())
        .await
        .unwrap();
    assert_eq!(
        replacement.artifact_storage_key,
        attached.artifact_storage_key
    );
    assert_eq!(replacement.attachment_revision, 4);
    assert!(replacement.reuploaded_after_changes_requested);
    assert_eq!(
        service.prepare_publish_artifact_upload(&upload).await,
        Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
    );
    assert_eq!(
        service.attach_publish_artifact(upload.clone()).await,
        Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
    );
    assert_eq!(
        service.attach_publish_artifact(reupload).await.unwrap(),
        replacement
    );
    let latest = service
        .publish_request_status_snapshot("request-1", Some(&owner_actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.attachment_revision, Some(4));
    assert_eq!(latest.request.revision, 4);

    let mut unauthorized = upload;
    let unauthorized_id = Uuid::new_v4();
    unauthorized.actor_principal = serde_json::json!({"kind":"user","user_id":unauthorized_id,"subject":format!("user:{unauthorized_id}")});
    unauthorized.context.actor_id = unauthorized_id;
    assert_eq!(
        service.prepare_publish_artifact_upload(&unauthorized).await,
        Err(ModuleGovernanceError::PublishRequestArtifactUploadUnauthorized)
    );
}

#[tokio::test]
async fn artifact_download_snapshot_requires_current_user_and_exact_attachment_receipt() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    database.execute_unprepared("CREATE TABLE registry_publish_requests (
        id TEXT PRIMARY KEY, slug TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 2,
        requested_by_principal TEXT NOT NULL, publisher_principal TEXT,
        artifact_storage_key TEXT, artifact_content_type TEXT, artifact_checksum_sha256 TEXT, artifact_size INTEGER);
        CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal TEXT NOT NULL);
        CREATE TABLE registry_publish_artifact_operations (operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, expected_revision INTEGER NOT NULL, artifact_storage_key TEXT NOT NULL, checksum_sha256 TEXT NOT NULL, artifact_size INTEGER NOT NULL, content_type TEXT NOT NULL);").await.unwrap();
    let requester = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let other = Uuid::new_v4();
    let user = |id: Uuid, manager| ModuleGovernanceActorContext {
        principal: serde_json::json!({"kind":"user","user_id":id,"subject":format!("user:{id}")}),
        can_manage_modules: manager,
    };
    let requester = user(requester, false);
    let owner = user(owner, false);
    let manager = user(other, true);
    let other = user(other, false);
    let runner = ModuleGovernanceActorContext {
        principal: serde_json::json!({"kind":"runner","subject":"remote-runner:worker"}),
        can_manage_modules: true,
    };
    let checksum = "a".repeat(64);
    let key = format!("registry-publish-artifact/objects/platform/sha256/aa/aa/{checksum}");
    for (id, storage_key, size, receipt) in [
        ("attached", key.as_str(), 7, true),
        ("foreign", "media/objects/platform/other", 7, true),
        ("oversized", key.as_str(), 999999999, true),
        ("empty", key.as_str(), 0, true),
        ("unproven", key.as_str(), 7, false),
    ] {
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO registry_publish_requests (id,slug,requested_by_principal,artifact_storage_key,artifact_content_type,artifact_checksum_sha256,artifact_size) VALUES (?,'sample',?,?,'application/wasm',?,?)",
            vec![id.into(), requester.principal.to_string().into(), storage_key.into(), checksum.clone().into(), size.into()]
        )).await.unwrap();
        if receipt {
            database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
                "INSERT INTO registry_publish_artifact_operations SELECT ?,id,1,artifact_storage_key,artifact_checksum_sha256,artifact_size,artifact_content_type FROM registry_publish_requests WHERE id=?",
                vec![id.into(),id.into()])).await.unwrap();
        }
    }
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let attached = service
        .publish_artifact_download_snapshot("attached", &requester)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attached.storage_key, key);
    assert_eq!(attached.content_type, "application/wasm");
    assert_eq!(attached.checksum_sha256, checksum);
    assert_eq!(attached.size_bytes, 7);
    assert_eq!(attached.attachment_revision, 2);
    for unauthorized in [&other, &runner] {
        assert_eq!(
            service
                .publish_artifact_download_snapshot("attached", unauthorized)
                .await,
            Err(ModuleGovernanceError::PublishRequestArtifactDownloadUnauthorized)
        );
    }
    for id in ["foreign", "oversized", "empty", "unproven", "missing"] {
        assert!(
            service
                .publish_artifact_download_snapshot(id, &requester)
                .await
                .unwrap()
                .is_none(),
            "{id}"
        );
    }
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO registry_module_owners VALUES ('sample',?)",
            vec![owner.principal.to_string().into()],
        ))
        .await
        .unwrap();
    assert_eq!(
        service
            .publish_artifact_download_snapshot("attached", &requester)
            .await,
        Err(ModuleGovernanceError::PublishRequestArtifactDownloadUnauthorized)
    );
    assert_eq!(
        service
            .publish_artifact_download_snapshot("attached", &owner)
            .await
            .unwrap(),
        Some(attached.clone())
    );
    assert_eq!(
        service
            .publish_artifact_download_snapshot("attached", &manager)
            .await
            .unwrap(),
        Some(attached.clone())
    );
    // A same-content upload is a distinct delivery witness. A caller that
    // buffered the earlier generation must refuse to discharge those bytes.
    database.execute_unprepared("UPDATE registry_publish_requests SET revision=3 WHERE id='attached';
        INSERT INTO registry_publish_artifact_operations SELECT 'second',id,2,artifact_storage_key,artifact_checksum_sha256,artifact_size,artifact_content_type FROM registry_publish_requests WHERE id='attached'").await.unwrap();
    let current = service
        .publish_artifact_download_snapshot("attached", &owner)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.attachment_revision, 3);
    assert_ne!(current, attached);
    database.execute_unprepared("INSERT INTO registry_publish_artifact_operations SELECT 'ambiguous',request_id,expected_revision,artifact_storage_key,checksum_sha256,artifact_size,content_type FROM registry_publish_artifact_operations WHERE operation_id='second'").await.unwrap();
    assert!(
        service
            .publish_artifact_download_snapshot("attached", &owner)
            .await
            .unwrap()
            .is_none()
    );
}
