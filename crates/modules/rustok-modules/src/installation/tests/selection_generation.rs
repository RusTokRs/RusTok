#![allow(unused_imports)]
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{
    ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    PermissionContinuityEvaluationRequest, ReleasePermissionAdmissionRequest,
    ScopedPermissionProjectionRequest,
};
use rustok_core::MigrationSource;
use rustok_sandbox::{CapabilityGrant, CapabilityName, ExecutionPhase, SandboxPolicy};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, TryGetable};
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

use super::super::*;
use crate::backend::SupportedBackend;
use crate::{
    AdmissionReverificationPolicyRevision, ArtifactInstallationResolveError, ArtifactModuleKind,
    ArtifactPayloadKind, ArtifactReleaseRef, ArtifactUiContribution, ArtifactUiContributionContent,
    ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure,
    ModuleArtifactDescriptor, ModuleCommandContext, ModuleDependencyLockGraph,
    TransitionCheckpointStore, TrustEvidenceKind, TrustEvidenceReference, TrustPolicyRevision,
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};

use super::fixtures::*;
use crate::installation::helpers::{positive_revision, validate_lifecycle_command};
use crate::installation::locks::{
    acquire_artifact_serving_locks, active_predecessor_installation,
    advance_artifact_selection_generation, assert_no_other_unresolved_governed_checkpoint,
    assert_no_unresolved_governed_checkpoint,
};
use crate::installation::store::{
    MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES, ensure_no_active_transition_for_reverification,
    validate_migration_checkpoint_request,
};
use crate::installation::ui_resources::{
    ArtifactUiResource, ArtifactUiResourceKind, artifact_ui_resources,
};

#[tokio::test]
async fn selection_generation_is_scope_bound_and_transactional() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, selection_generation INTEGER NOT NULL DEFAULT 0 CHECK (selection_generation >= 0), PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
    let tenant_id = Uuid::new_v4();
    let other = Uuid::new_v4();
    let slug = "sample_module";
    let initial = ArtifactSelectionGeneration::capture(&db, tenant_id, slug)
        .await
        .unwrap();
    let other_initial = ArtifactSelectionGeneration::capture(&db, other, slug)
        .await
        .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    initial.require_current_on(&tx).await.unwrap();
    tx.commit().await.unwrap();
    assert!(
        initial.is_current(&db).await.unwrap(),
        "lock-only must not advance generation"
    );

    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    let scope = ModuleInstallationScope::Tenant { tenant_id };
    acquire_artifact_activation_lock(&tx, &scope, slug)
        .await
        .unwrap();
    advance_artifact_selection_generation(&tx, &scope, slug)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(
        initial.is_current(&db).await.unwrap(),
        "rollback must not advance generation"
    );

    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    acquire_artifact_activation_lock(&tx, &scope, slug)
        .await
        .unwrap();
    advance_artifact_selection_generation(&tx, &scope, slug)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(!initial.is_current(&db).await.unwrap());
    assert!(other_initial.is_current(&db).await.unwrap());

    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    acquire_artifact_activation_lock(&tx, &ModuleInstallationScope::Platform, slug)
        .await
        .unwrap();
    advance_artifact_selection_generation(&tx, &ModuleInstallationScope::Platform, slug)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(!other_initial.is_current(&db).await.unwrap());
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(initial.require_current_on(&tx).await.is_err());
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn postgres_selection_generation_is_rechecked_after_lock_wait() {
    use std::time::Duration;
    let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    let schema = format!("selection_generation_{}", Uuid::new_v4().simple());
    db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let setup = db.begin().await.unwrap();
    setup
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .unwrap();
    setup.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, selection_generation BIGINT NOT NULL DEFAULT 0 CHECK (selection_generation >= 0), PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
    setup.commit().await.unwrap();
    let tenant = Uuid::new_v4();
    let slug = "sample_module";
    let writer = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    writer
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .unwrap();
    let generation = ArtifactSelectionGeneration::load_on(&writer, tenant, slug)
        .await
        .unwrap();
    acquire_artifact_activation_lock(&writer, &ModuleInstallationScope::Platform, slug)
        .await
        .unwrap();
    advance_artifact_selection_generation(&writer, &ModuleInstallationScope::Platform, slug)
        .await
        .unwrap();
    let worker_db = db.clone();
    let worker_schema = schema.clone();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let mut worker = tokio::spawn(async move {
        let tx = crate::backend::begin_fenced_transaction(&worker_db)
            .await
            .unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
            .await
            .unwrap();
        ready_tx.send(()).unwrap();
        let result = generation.require_current_on(&tx).await;
        tx.rollback().await.unwrap();
        result
    });
    ready_rx.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut worker)
            .await
            .is_err()
    );
    writer.commit().await.unwrap();
    assert!(matches!(
        worker.await.unwrap(),
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
