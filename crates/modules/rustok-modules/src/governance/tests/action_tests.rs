#![allow(unused_imports)]

use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, Value};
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

#[tokio::test]
async fn release_yank_persists_release_and_audit_fact_together() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_module_releases (\
                id TEXT PRIMARY KEY, request_id TEXT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                publisher_principal TEXT NOT NULL, status TEXT NOT NULL, yanked_reason TEXT NULL,\
                yanked_by_principal TEXT NULL, yanked_at TEXT NULL, artifact_storage_key TEXT NULL,\
                checksum_sha256 TEXT NULL, artifact_size INTEGER NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_release_unyank_operations (release_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER NULL)",
        "CREATE TABLE registry_release_yank_operations (\
                operation_id TEXT PRIMARY KEY NOT NULL, expected_revision INTEGER NULL, release_id TEXT NOT NULL,\
                idempotency_key TEXT NOT NULL, actor_id TEXT NOT NULL, trace_id TEXT NOT NULL,\
                correlation_id TEXT NOT NULL, actor_principal TEXT NOT NULL,\
                actor_can_manage_modules INTEGER NOT NULL, reason TEXT NOT NULL,\
                reason_code TEXT NOT NULL, resulting_status TEXT NOT NULL,\
                committed_at TEXT NOT NULL, UNIQUE (release_id, idempotency_key)\
             )",
        "INSERT INTO registry_module_releases (\
                id, request_id, slug, version, publisher_principal, status, artifact_storage_key,\
                checksum_sha256, artifact_size, updated_at\
             ) VALUES (\
                'release-1', 'request-1', 'sample_module', '1.0.0', '{\"subject\":\"publisher\"}', 'active',\
                'registry/sample-1.0.0', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 42, datetime('now')\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }
    let actor_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();
    let command = ModuleReleaseYankCommand {
        expected_revision: 1,
        slug: "sample_module".to_string(),
        version: "1.0.0".to_string(),
        reason: "critical regression".to_string(),
        reason_code: "critical_regression".to_string(),
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: format!("test:yank:{idempotency_key}"),
            correlation_id: idempotency_key,
            idempotency_key,
        },
        actor_principal: serde_json::json!({
            "kind": "user",
            "user_id": actor_id,
            "subject": format!("user:{actor_id}"),
        }),
        actor_can_manage_modules: true,
    };
    let previous_authority = registry_authority_fixture(&database).await;
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    service
        .yank_release(command.clone())
        .await
        .expect("yank release");
    assert!(!previous_authority.is_current(&database).await.unwrap());
    let authority = crate::ArtifactRegistryExecutionAuthority::capture(
        &database,
        &ArtifactReleaseRef {
            slug: "sample_module".into(),
            version: "1.0.0".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
    )
    .await
    .unwrap();
    service
        .yank_release(command.clone())
        .await
        .expect("exact yank replay");
    let mut stale = command.clone();
    stale.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.yank_release(stale).await,
        Err(ModuleGovernanceError::RegistryGovernanceRevisionConflict {
            expected: 1,
            current: 2
        })
    );
    let mut changed_revision = command.clone();
    changed_revision.expected_revision = 2;
    assert_eq!(
        service.yank_release(changed_revision).await,
        Err(ModuleGovernanceError::ReleaseYankIdempotencyConflict)
    );
    // The same UUID cannot change its action from un-yank to yank.
    let opposite_key = Uuid::new_v4();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_release_unyank_operations (release_id, idempotency_key) VALUES ('release-1', ?)",
        vec![opposite_key.to_string().into()])).await.unwrap();
    let mut conflicting = command.clone();
    conflicting.context.idempotency_key = opposite_key;
    conflicting.expected_revision = 2;
    assert_eq!(
        service.yank_release(conflicting).await,
        Err(ModuleGovernanceError::ReleaseYankIdempotencyConflict)
    );
    let mut changed_replay = command;
    changed_replay.context.trace_id = "test:yank:changed-trace".to_string();
    changed_replay.context.correlation_id = Uuid::new_v4();
    service
        .yank_release(changed_replay)
        .await
        .expect("changed observability context replays yank");
    assert!(authority.is_current(&database).await.unwrap());
    let release = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, yanked_reason, artifact_storage_key, checksum_sha256, artifact_size \
                 FROM registry_module_releases"
                .to_string(),
        ))
        .await
        .expect("release query")
        .expect("release row");
    assert_eq!(
        release.try_get::<String>("", "status").expect("status"),
        "yanked"
    );
    assert_eq!(
        release
            .try_get::<String>("", "yanked_reason")
            .expect("reason"),
        "critical regression"
    );
    assert_eq!(
        release
            .try_get::<String>("", "artifact_storage_key")
            .expect("artifact storage key"),
        "registry/sample-1.0.0"
    );
    assert_eq!(
        release
            .try_get::<String>("", "checksum_sha256")
            .expect("artifact checksum"),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(
        release
            .try_get::<i64>("", "artifact_size")
            .expect("artifact size"),
        42
    );
    let event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT request_id, release_id, event_type FROM registry_governance_events".to_string(),
        ))
        .await
        .expect("event query")
        .expect("event row");
    assert_eq!(
        event.try_get::<String>("", "request_id").expect("request"),
        "request-1"
    );
    assert_eq!(
        event.try_get::<String>("", "release_id").expect("release"),
        "release-1"
    );
    assert_eq!(
        event
            .try_get::<String>("", "event_type")
            .expect("event type"),
        "release_yanked"
    );
}

#[tokio::test]
async fn release_unyank_is_a_separate_idempotent_transition() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_module_releases (\
                id TEXT PRIMARY KEY, request_id TEXT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                publisher_principal TEXT NOT NULL, status TEXT NOT NULL, yanked_reason TEXT NULL,\
                yanked_by_principal TEXT NULL, yanked_at TEXT NULL, artifact_storage_key TEXT NULL,\
                checksum_sha256 TEXT NULL, artifact_size INTEGER NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_release_yank_operations (release_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER NULL)",
        "CREATE TABLE registry_release_unyank_operations (\
                operation_id TEXT PRIMARY KEY NOT NULL, expected_revision INTEGER NULL, release_id TEXT NOT NULL,\
                idempotency_key TEXT NOT NULL, actor_id TEXT NOT NULL, trace_id TEXT NOT NULL,\
                correlation_id TEXT NOT NULL, actor_principal TEXT NOT NULL,\
                actor_can_manage_modules INTEGER NOT NULL, reason TEXT NOT NULL,\
                reason_code TEXT NOT NULL, resulting_status TEXT NOT NULL,\
                committed_at TEXT NOT NULL, UNIQUE (release_id, idempotency_key)\
             )",
        "INSERT INTO registry_module_releases (\
                id, request_id, slug, version, publisher_principal, status, yanked_reason,\
                yanked_by_principal, yanked_at, artifact_storage_key, checksum_sha256,\
                artifact_size, updated_at\
             ) VALUES (\
                'release-1', 'request-1', 'sample_module', '1.0.0', '{\"subject\":\"publisher\"}',\
                'yanked', 'critical regression', '{\"subject\":\"operator\"}', datetime('now'),\
                'registry/sample-1.0.0',\
                'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 42, datetime('now')\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }
    let actor_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();
    let command = ModuleReleaseUnyankCommand {
        expected_revision: 1,
        slug: "sample_module".to_string(),
        version: "1.0.0".to_string(),
        reason: "regression report was withdrawn".to_string(),
        reason_code: "erroneous_yank".to_string(),
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: format!("test:unyank:{idempotency_key}"),
            correlation_id: Uuid::new_v4(),
            idempotency_key,
        },
        actor_principal: serde_json::json!({
            "kind": "user",
            "user_id": actor_id,
            "subject": format!("user:{actor_id}"),
        }),
        actor_can_manage_modules: true,
    };
    let previous_authority = registry_authority_fixture(&database).await;
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let result = service
        .unyank_release(command.clone())
        .await
        .expect("un-yank release");
    assert_eq!(result.status, "active");
    assert!(!previous_authority.is_current(&database).await.unwrap());
    let authority = crate::ArtifactRegistryExecutionAuthority::capture(
        &database,
        &ArtifactReleaseRef {
            slug: "sample_module".into(),
            version: "1.0.0".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
    )
    .await
    .unwrap();
    service
        .unyank_release(command)
        .await
        .expect("exact un-yank replay");
    assert!(authority.is_current(&database).await.unwrap());

    let release = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, yanked_reason, checksum_sha256 FROM registry_module_releases"
                .to_string(),
        ))
        .await
        .expect("release query")
        .expect("release row");
    assert_eq!(
        release.try_get::<String>("", "status").expect("status"),
        "active"
    );
    assert!(
        release
            .try_get::<Option<String>>("", "yanked_reason")
            .expect("yanked reason")
            .is_none()
    );
    assert_eq!(
        release
            .try_get::<String>("", "checksum_sha256")
            .expect("artifact checksum"),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type, details FROM registry_governance_events".to_string(),
        ))
        .await
        .expect("event query")
        .expect("event row");
    assert_eq!(
        event
            .try_get::<String>("", "event_type")
            .expect("event type"),
        "release_unyanked"
    );
    assert!(
        event
            .try_get::<String>("", "details")
            .expect("event details")
            .contains("critical regression"),
        "un-yank audit event must preserve the previous yank facts"
    );
}

#[tokio::test]
async fn owner_transfer_persists_binding_and_audit_fact_together() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_module_owners (\
                slug TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, owner_principal TEXT NOT NULL, \
                bound_by_principal TEXT NOT NULL, bound_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_owner_transfer_operations (\
                operation_id TEXT PRIMARY KEY, expected_revision INTEGER NULL, slug TEXT NOT NULL, idempotency_key TEXT NOT NULL,\
                actor_id TEXT NOT NULL, trace_id TEXT NOT NULL, correlation_id TEXT NOT NULL,\
                previous_owner_principal TEXT NOT NULL, new_owner_principal TEXT NOT NULL,\
                actor_principal TEXT NOT NULL, actor_can_manage_modules INTEGER NOT NULL,\
                reason TEXT NOT NULL, reason_code TEXT NOT NULL, committed_at TEXT NOT NULL,\
                UNIQUE (slug, idempotency_key)\
             )",
        "INSERT INTO registry_module_owners (\
                slug, owner_principal, bound_by_principal, bound_at, updated_at\
             ) VALUES (\
                'sample_module', '{\"kind\":\"user\",\"id\":\"previous\"}', \
                '{\"kind\":\"user\",\"id\":\"operator\"}', datetime('now'), datetime('now')\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }
    let unrelated_actor_id = Uuid::new_v4();
    let operator_actor_id = Uuid::new_v4();
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    assert_eq!(
            service
                .transfer_owner(ModuleOwnerTransferCommand {
                    expected_revision: 1,                    slug: "sample_module".to_string(),
                    new_owner_principal: serde_json::json!({ "kind": "user", "id": "next" }),
                    context: ModuleCommandContext {
                        actor_id: unrelated_actor_id,
                        tenant_id: None,
                        trace_id: "test:owner-transfer:unauthorized".to_string(),
                        correlation_id: Uuid::new_v4(),
                        idempotency_key: Uuid::new_v4(),
                    },
                    actor_principal: serde_json::json!({ "kind": "user", "user_id": unrelated_actor_id, "subject": format!("user:{unrelated_actor_id}") }),
                    actor_can_manage_modules: false,
                    reason: "maintenance handoff".to_string(),
                    reason_code: "maintenance_handoff".to_string(),
                })
                .await,
            Err(ModuleGovernanceError::OwnerTransferUnauthorized)
        );
    let command = ModuleOwnerTransferCommand {
        expected_revision: 1,
        slug: "sample_module".to_string(),
        new_owner_principal: serde_json::json!({ "kind": "user", "id": "next" }),
        context: ModuleCommandContext {
            actor_id: operator_actor_id,
            tenant_id: None,
            trace_id: "test:owner-transfer:success".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        actor_principal: serde_json::json!({ "kind": "user", "user_id": operator_actor_id, "subject": format!("user:{operator_actor_id}") }),
        actor_can_manage_modules: true,
        reason: "maintenance handoff".to_string(),
        reason_code: "maintenance_handoff".to_string(),
    };
    assert!(
        !service
            .owner_transfer_preflight_replay(&command)
            .await
            .unwrap()
    );
    let mut unrelated = command.clone();
    unrelated.actor_can_manage_modules = false;
    unrelated.context.actor_id = unrelated_actor_id;
    unrelated.actor_principal = serde_json::json!({"kind":"user","user_id":unrelated_actor_id});
    unrelated.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.owner_transfer_preflight_replay(&unrelated).await,
        Err(ModuleGovernanceError::OwnerTransferUnauthorized)
    );
    let preview_actor = ModuleGovernanceActorContext {
        principal: command.actor_principal.clone(),
        can_manage_modules: true,
    };
    let preview_target = serde_json::json!({"kind":"user","user_id":Uuid::new_v4()});
    service
        .preview_owner_transfer("sample_module", &preview_actor, &preview_target, Some(1))
        .await
        .unwrap();
    assert_eq!(
        service
            .preview_owner_transfer(
                "sample_module",
                &ModuleGovernanceActorContext {
                    principal: unrelated.actor_principal.clone(),
                    can_manage_modules: false,
                },
                &preview_target,
                None
            )
            .await,
        Err(ModuleGovernanceError::OwnerTransferUnauthorized)
    );
    assert_eq!(
        service
            .preview_owner_transfer("sample_module", &preview_actor, &preview_target, Some(2))
            .await,
        Err(ModuleGovernanceError::RegistryGovernanceRevisionConflict {
            expected: 2,
            current: 1
        })
    );
    service
        .transfer_owner(command.clone())
        .await
        .expect("transfer owner");
    assert!(
        service
            .owner_transfer_preflight_replay(&command)
            .await
            .unwrap()
    );
    service
        .transfer_owner(command.clone())
        .await
        .expect("exact owner-transfer replay");
    let mut stale = command.clone();
    stale.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.transfer_owner(stale).await,
        Err(ModuleGovernanceError::RegistryGovernanceRevisionConflict {
            expected: 1,
            current: 2
        })
    );
    let mut changed_revision = command.clone();
    changed_revision.expected_revision = 2;
    assert_eq!(
        service
            .owner_transfer_preflight_replay(&changed_revision)
            .await,
        Err(ModuleGovernanceError::OwnerTransferIdempotencyConflict)
    );
    assert_eq!(
        service.transfer_owner(changed_revision).await,
        Err(ModuleGovernanceError::OwnerTransferIdempotencyConflict)
    );
    let mut changed_replay = command;
    changed_replay.context.trace_id = "test:owner-transfer:changed-trace".to_string();
    changed_replay.context.correlation_id = Uuid::new_v4();
    service
        .transfer_owner(changed_replay)
        .await
        .expect("changed observability context replays owner transfer");
    let binding = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT owner_principal, bound_by_principal FROM registry_module_owners".to_string(),
        ))
        .await
        .expect("binding query")
        .expect("binding row");
    let owner: serde_json::Value = serde_json::from_str(
        &binding
            .try_get::<String>("", "owner_principal")
            .expect("owner"),
    )
    .expect("owner JSON");
    assert_eq!(owner["id"], "next");
    let owner_snapshot = SeaOrmModuleGovernanceService::new(database.clone())
        .owner_binding_snapshot("sample_module")
        .await
        .expect("owner binding projection")
        .expect("owner binding");
    assert_eq!(owner_snapshot.owner_principal["id"], "next");
    assert_eq!(
        owner_snapshot.bound_by_principal["user_id"],
        operator_actor_id.to_string()
    );
    let event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type, request_id, release_id, details FROM registry_governance_events"
                .to_string(),
        ))
        .await
        .expect("event query")
        .expect("event row");
    assert_eq!(
        event
            .try_get::<String>("", "event_type")
            .expect("event type"),
        "owner_transferred"
    );
    assert_eq!(
        event
            .try_get::<Option<String>>("", "request_id")
            .expect("request id"),
        None
    );
    assert_eq!(
        event
            .try_get::<Option<String>>("", "release_id")
            .expect("release id"),
        None
    );
    let details: serde_json::Value = serde_json::from_str(
        &event
            .try_get::<String>("", "details")
            .expect("event details"),
    )
    .expect("details JSON");
    assert_eq!(details["reason_code"], "maintenance_handoff");
    assert_eq!(
        details["owner_transition"]["previous_owner"]["id"],
        "previous"
    );
    assert_eq!(details["owner_transition"]["new_owner"]["id"], "next");
}

#[tokio::test]
async fn hold_then_resume_preserves_predecessor_state_and_audit_facts() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL,\
                artifact_origin TEXT NOT NULL,\
                publisher_principal TEXT NULL, held_by_principal TEXT NULL, held_reason TEXT NULL,\
                held_reason_code TEXT NULL, held_at TEXT NULL, held_from_status TEXT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal TEXT NOT NULL)",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publish_request_review_operations (\
                operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, operation_kind TEXT NOT NULL,\
                idempotency_key TEXT NOT NULL, expected_revision INTEGER NOT NULL, actor_id TEXT NOT NULL,\
                trace_id TEXT NOT NULL, correlation_id TEXT NOT NULL, actor_principal TEXT NOT NULL,\
                reason TEXT NOT NULL, reason_code TEXT NOT NULL, resulting_status TEXT NOT NULL,\
                resulting_revision INTEGER NOT NULL, committed_at TEXT NOT NULL,\
                UNIQUE (request_id, idempotency_key)\
             )",
        "INSERT INTO registry_publish_requests (\
                id, slug, version, status, artifact_origin, publisher_principal, updated_at\
             ) VALUES (\
                'request-1', 'sample_module', '1.0.0', 'approved', 'platform_built', \
                '{\"kind\":\"user\",\"id\":\"publisher\"}', datetime('now')\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let actor_id = Uuid::new_v4();
    let actor_principal = serde_json::json!({
        "kind": "user",
        "user_id": actor_id,
        "subject": format!("user:{actor_id}"),
    });
    assert_eq!(
        service
            .hold_publish_request(ModulePublishRequestHoldCommand {
                request_id: "request-1".to_string(),
                expected_revision: 2,
                context: ModuleCommandContext {
                    actor_id,
                    tenant_id: None,
                    trace_id: "test:review:stale".to_string(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
                actor_principal: actor_principal.clone(),
                actor_can_manage_modules: true,
                reason: "release window".to_string(),
                reason_code: "release_window".to_string(),
            })
            .await,
        Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: 2,
            current: 1,
        })
    );
    let idempotency_key = Uuid::new_v4();
    let hold = ModulePublishRequestHoldCommand {
        request_id: "request-1".to_string(),
        expected_revision: 1,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: format!("test:review:{idempotency_key}"),
            correlation_id: idempotency_key,
            idempotency_key,
        },
        actor_principal: actor_principal.clone(),
        actor_can_manage_modules: false,
        reason: "release window".to_string(),
        reason_code: "release_window".to_string(),
    };
    assert_eq!(
        service.hold_publish_request(hold.clone()).await,
        Err(ModuleGovernanceError::PublishRequestReviewUnauthorized)
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO registry_module_owners (slug, owner_principal) VALUES ('sample_module', ?)",
        [actor_principal.to_string().into()],
    )).await.expect("bind current reviewer");
    let held = service
        .hold_publish_request(hold.clone())
        .await
        .expect("hold request");
    assert_eq!(held.resulting_status, "on_hold");
    assert_eq!(held.resulting_revision, 2);
    assert_eq!(
        service.hold_publish_request(hold.clone()).await.unwrap(),
        held
    );
    let mut changed_revision = hold.clone();
    changed_revision.expected_revision = 2;
    assert_eq!(
        service.hold_publish_request(changed_revision).await,
        Err(ModuleGovernanceError::PublishRequestReviewIdempotencyConflict)
    );
    let mut changed_replay = hold.clone();
    changed_replay.context.trace_id = "test:review:changed-trace".to_string();
    changed_replay.context.correlation_id = Uuid::new_v4();
    service
        .hold_publish_request(changed_replay)
        .await
        .expect("changed observability context replays hold");
    // An actor who was owner at review time no longer has owner authority
    // after the binding changes, not even for an otherwise valid replay.
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE registry_module_owners SET owner_principal = ? WHERE slug = 'sample_module'",
            [serde_json::json!({"kind":"user", "user_id":Uuid::new_v4()})
                .to_string()
                .into()],
        ))
        .await
        .expect("transfer owner");
    assert_eq!(
        service.hold_publish_request(hold.clone()).await,
        Err(ModuleGovernanceError::PublishRequestReviewUnauthorized)
    );
    let resume_idempotency_key = Uuid::new_v4();
    let resume = ModulePublishRequestResumeCommand {
        request_id: "request-1".to_string(),
        expected_revision: 2,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: format!("test:review:{resume_idempotency_key}"),
            correlation_id: resume_idempotency_key,
            idempotency_key: resume_idempotency_key,
        },
        actor_principal: actor_principal.clone(),
        actor_can_manage_modules: true,
        reason: "window closed".to_string(),
        reason_code: "review_complete".to_string(),
    };
    let resumed = service
        .resume_publish_request(resume.clone())
        .await
        .expect("resume request");
    assert_eq!(resumed.resulting_status, "approved");
    assert_eq!(resumed.resulting_revision, 3);
    let request = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, held_from_status FROM registry_publish_requests".to_string(),
        ))
        .await
        .expect("request query")
        .expect("request row");
    assert_eq!(
        request.try_get::<String>("", "status").expect("status"),
        "approved"
    );
    assert_eq!(
        request
            .try_get::<String>("", "held_from_status")
            .expect("held predecessor"),
        "approved"
    );
    let events = database
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type FROM registry_governance_events ORDER BY created_at, id".to_string(),
        ))
        .await
        .expect("event query");
    assert_eq!(events.len(), 2);
    let event_types = events
        .iter()
        .map(|event| {
            event
                .try_get::<String>("", "event_type")
                .expect("event type")
        })
        .collect::<Vec<_>>();
    assert!(event_types.iter().any(|event| event == "request_held"));
    assert!(event_types.iter().any(|event| event == "request_resumed"));
    let mut fresh_hold = hold.clone();
    fresh_hold.expected_revision = 3;
    fresh_hold.actor_can_manage_modules = true;
    fresh_hold.context.idempotency_key = Uuid::new_v4();
    let latest = service.hold_publish_request(fresh_hold).await.unwrap();
    assert_eq!(latest.resulting_revision, 4);
    assert_eq!(latest.resulting_status, "on_hold");
    assert_eq!(
        service
            .resume_publish_request(resume.clone())
            .await
            .unwrap(),
        resumed,
        "a replay confirms original resume, not later hold"
    );
    // An unproven/corrupt historical receipt cannot fabricate an outcome.
    database.execute_unprepared("UPDATE registry_publish_request_review_operations SET resulting_revision=99 WHERE operation_kind='resume'").await.unwrap();
    assert!(matches!(
        service.resume_publish_request(resume).await,
        Err(ModuleGovernanceError::Store(_))
    ));
}
