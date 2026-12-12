use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    Statement, TransactionTrait,
};
use tracing::{error, info, instrument};
use uuid::Uuid;

use crate::build::{
    ActiveModel as BuildActiveModel, BuildStage, BuildStatus, Entity as BuildEntity, Model as Build,
};
use crate::{BuildEvent, BuildEventPublisher, BuildRequest, NoopBuildEventPublisher};
use rustok_api::manifest_hash::hash_manifest_snapshot;

const MAX_HISTORY_PAGE_SIZE: u64 = 100;
const MAX_HISTORY_OFFSET: u64 = 1_000_000;

pub struct BuildService {
    db: DatabaseConnection,
    event_publisher: Arc<dyn BuildEventPublisher>,
}

impl std::fmt::Debug for BuildService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuildService").finish()
    }
}

impl BuildService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            event_publisher: Arc::new(NoopBuildEventPublisher),
        }
    }

    pub fn with_event_publisher(
        db: DatabaseConnection,
        event_publisher: Arc<dyn BuildEventPublisher>,
    ) -> Self {
        Self {
            db,
            event_publisher,
        }
    }

    pub fn with_runtime(
        db: DatabaseConnection,
        event_publisher: Arc<dyn BuildEventPublisher>,
    ) -> Self {
        Self {
            db,
            event_publisher,
        }
    }

    pub async fn request_build(&self, request: BuildRequest) -> anyhow::Result<Build> {
        let (build, created) = Self::request_build_on_connection(&self.db, request).await?;

        if created {
            info!(build_id = %build.id, "Build requested");
            self.event_publisher
                .publish(BuildEvent::BuildRequested {
                    build_id: build.id,
                    requested_by: build.requested_by.clone(),
                })
                .await?;
        }

        Ok(build)
    }

    pub async fn request_build_on_connection<C>(
        db: &C,
        request: BuildRequest,
    ) -> anyhow::Result<(Build, bool)>
    where
        C: sea_orm::ConnectionTrait,
    {
        anyhow::ensure!(
            !crate::candidate::is_candidate_ref(&request.manifest_ref),
            "composition candidates require an immutable binding"
        );
        let manifest_hash = compute_build_request_hash(&request);
        if let Some(existing) = Self::find_build_by_hash_on(db, &manifest_hash)
            .await?
            .filter(|existing| existing.status == BuildStatus::Success)
        {
            info!(
                build_id = %existing.id,
                "Build with same immutable execution plan already exists, returning existing build"
            );
            return Ok((existing, false));
        }
        Self::insert_build_on_connection(db, request, manifest_hash, None).await
    }

    /// Queue or reuse one immutable native candidate while the caller holds
    /// the serving-composition fence. PostgreSQL callers use READ COMMITTED;
    /// SQLite callers reserve the database writer before reaching this method.
    pub async fn request_candidate_on_connection(
        transaction: &DatabaseTransaction,
        request: BuildRequest,
        binding: crate::BuildCandidateBinding,
    ) -> anyhow::Result<(Build, bool)> {
        use crate::build::Column;

        binding.validate_for(
            &request.manifest_ref,
            request.manifest_revision,
            &request.manifest_snapshot,
        )?;
        anyhow::ensure!(
            request.artifact_identity == binding.target_manifest_hash,
            "candidate target identity is inconsistent"
        );
        let manifest_hash = binding.request_hash(&request.profile, &request.execution_plan);
        match transaction.get_database_backend() {
            DbBackend::Postgres => {
                // After the serving-composition fence, serialize lookup and
                // insertion for this identity until the owning receipt commits.
                transaction
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                        [format!("rustok-build:candidate:{manifest_hash}").into()],
                    ))
                    .await?;
            }
            DbBackend::Sqlite => {
                // The caller acquired the database writer reservation with its
                // serving-composition fence.
            }
            _ => anyhow::bail!("unsupported native candidate queue database backend"),
        }

        let reusable = Condition::any()
            .add(Column::Status.eq(BuildStatus::Running))
            .add(
                Condition::all()
                    .add(Column::Status.eq(BuildStatus::Queued))
                    .add(Column::Stage.eq(BuildStage::Pending)),
            )
            .add(
                Condition::all()
                    .add(Column::Status.eq(BuildStatus::Success))
                    .add(Column::Stage.eq(BuildStage::Complete)),
            );
        if let Some(existing) = BuildEntity::find()
            .filter(Column::ManifestHash.eq(&manifest_hash))
            .filter(Column::ManifestRef.eq(&request.manifest_ref))
            .filter(reusable)
            .order_by_asc(Column::CreatedAt)
            .order_by_asc(Column::Id)
            .one(transaction)
            .await?
        {
            let plan = crate::parse_execution_plan(existing.id, existing.modules_delta.as_ref())?;
            let existing_binding = crate::candidate::validated_candidate(&existing, &plan)?;
            anyhow::ensure!(
                existing_binding.as_ref() == Some(&binding),
                "queued candidate has an inconsistent binding"
            );
            return Ok((existing, false));
        }
        Self::insert_build_on_connection(transaction, request, manifest_hash, Some(binding)).await
    }

    async fn insert_build_on_connection<C>(
        db: &C,
        request: BuildRequest,
        manifest_hash: String,
        candidate: Option<crate::BuildCandidateBinding>,
    ) -> anyhow::Result<(Build, bool)>
    where
        C: ConnectionTrait,
    {
        let build = Build::new(
            request.manifest_ref,
            manifest_hash,
            request.manifest_revision,
            request.manifest_snapshot.clone(),
            request.requested_by,
            request.profile,
        );

        let mut modules_delta = serde_json::json!({
            "summary": request.modules_delta,
            "modules": request.modules,
            "execution_plan": request.execution_plan,
        });

        if let Some(binding) = candidate {
            binding.add_to(&mut modules_delta);
        }

        let active_model = BuildActiveModel {
            id: Set(build.id),
            status: Set(build.status.clone()),
            stage: Set(build.stage.clone()),
            progress: Set(build.progress),
            profile: Set(build.profile.clone()),
            manifest_ref: Set(build.manifest_ref.clone()),
            manifest_hash: Set(build.manifest_hash.clone()),
            manifest_revision: Set(build.manifest_revision),
            manifest_snapshot: Set(build.manifest_snapshot.clone()),
            modules_delta: Set(Some(modules_delta)),
            requested_by: Set(build.requested_by.clone()),
            reason: Set(request.reason),
            logs_url: Set(None),
            error_message: Set(None),
            started_at: Set(None),
            finished_at: Set(None),
            created_at: Set(build.created_at),
            updated_at: Set(build.updated_at),
        };

        // Return the persisted model, including the execution metadata and
        // reason populated above. Composition receipts and transport snapshots
        // serialize this result, so the pre-insert placeholder is incomplete.
        let build = active_model.insert(db).await?;

        Ok((build, true))
    }

    pub async fn get_build(&self, build_id: Uuid) -> anyhow::Result<Option<Build>> {
        Ok(BuildEntity::find_by_id(build_id).one(&self.db).await?)
    }

    pub async fn read_candidate_handoff(
        &self,
        build_id: Uuid,
    ) -> anyhow::Result<crate::BuildCandidateHandoff> {
        let build = self
            .get_build(build_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Build not found"))?;
        crate::candidate::completed_candidate_handoff(&build)
    }

    /// Exports build inputs only; this read neither claims the job nor checks
    /// that it can still be activated against the serving composition.
    pub async fn read_candidate_release_input(
        &self,
        build_id: Uuid,
    ) -> anyhow::Result<crate::BuildCandidateReleaseInput> {
        let build = self
            .get_build(build_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Build not found"))?;
        crate::candidate::release_input(&build)
    }

    /// Re-read the immutable candidate in the caller's admission transaction.
    /// PostgreSQL keeps the shared build row lock through commit. SQLite callers
    /// must already hold their owner's write reservation before this read.
    pub async fn read_candidate_release_input_in_transaction(
        transaction: &DatabaseTransaction,
        build_id: Uuid,
    ) -> anyhow::Result<crate::BuildCandidateReleaseInput> {
        let find = BuildEntity::find_by_id(build_id);
        let find = match transaction.get_database_backend() {
            DbBackend::Postgres => find.lock_shared(),
            DbBackend::Sqlite => find,
            _ => anyhow::bail!("unsupported candidate admission database backend"),
        };
        let build = find
            .one(transaction)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Build not found"))?;
        crate::candidate::release_input(&build)
    }

    pub async fn active_build(&self) -> anyhow::Result<Option<Build>> {
        Ok(BuildEntity::find()
            .filter(crate::build::Column::Status.is_in([BuildStatus::Queued, BuildStatus::Running]))
            .order_by_desc(crate::build::Column::CreatedAt)
            .one(&self.db)
            .await?)
    }

    pub async fn running_build(&self) -> anyhow::Result<Option<Build>> {
        Ok(BuildEntity::find()
            .filter(crate::build::Column::Status.eq(BuildStatus::Running))
            .order_by_desc(crate::build::Column::CreatedAt)
            .one(&self.db)
            .await?)
    }

    pub async fn next_queued_build(&self) -> anyhow::Result<Option<Build>> {
        Ok(BuildEntity::find()
            .filter(crate::build::Column::Status.eq(BuildStatus::Queued))
            .order_by_asc(crate::build::Column::CreatedAt)
            .one(&self.db)
            .await?)
    }

    /// Atomically claims a specific queued build for execution.
    ///
    /// The status predicate makes concurrent workers mutually exclusive for the same build:
    /// exactly one caller can transition queued to running.
    pub async fn claim_queued_build(&self, build_id: Uuid) -> anyhow::Result<Option<Build>> {
        let claimed = self
            .db
            .transaction::<_, Option<Build>, sea_orm::DbErr>(|txn| {
                Box::pin(async move {
                    let now = Utc::now();
                    let updated = BuildEntity::update_many()
                        .col_expr(
                            crate::build::Column::Status,
                            sea_orm::sea_query::Expr::value(BuildStatus::Running),
                        )
                        .col_expr(
                            crate::build::Column::StartedAt,
                            sea_orm::sea_query::Expr::value(Some(now)),
                        )
                        .col_expr(
                            crate::build::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now),
                        )
                        .filter(crate::build::Column::Id.eq(build_id))
                        .filter(crate::build::Column::Status.eq(BuildStatus::Queued))
                        .exec(txn)
                        .await?;

                    if updated.rows_affected != 1 {
                        return Ok(None);
                    }

                    BuildEntity::find_by_id(build_id).one(txn).await
                })
            })
            .await
            .map_err(|e| anyhow::anyhow!(format!("Failed to claim build {build_id}: {e}")))?;

        if let Some(build) = claimed.as_ref()
            && let Err(error) = self
                .event_publisher
                .publish(BuildEvent::BuildStarted {
                    build_id: build.id,
                    stage: build.stage.clone(),
                    progress: build.progress,
                })
                .await
        {
            // The claim has committed and execution has not started. Try to
            // record the notification failure rather than strand the claim.
            let cause = error.context(format!(
                "build {build_id} was claimed but its start notification failed"
            ));
            if let Err(record_error) = self
                .fail_build(build_id, "Build start notification failed".to_string())
                .await
            {
                return Err(cause.context(format!(
                    "could not reliably record or notify build failure: {record_error:#}"
                )));
            }
            return Err(cause);
        }

        Ok(claimed)
    }

    /// Claims the oldest queued build atomically.
    ///
    /// Concurrent workers may observe the same candidate, but only one can satisfy
    /// the queued-status compare-and-swap. The losing worker receives None.
    pub async fn claim_next_queued_build(&self) -> anyhow::Result<Option<Build>> {
        let candidate = self.next_queued_build().await?;
        let Some(candidate) = candidate else {
            return Ok(None);
        };

        self.claim_queued_build(candidate.id).await
    }

    pub async fn list_builds_page(&self, limit: u64, offset: u64) -> anyhow::Result<Vec<Build>> {
        validate_history_page(limit, offset)?;
        let builds = BuildEntity::find()
            .order_by_desc(crate::build::Column::CreatedAt)
            .offset(offset)
            .limit(limit)
            .all(&self.db)
            .await?;
        Ok(builds)
    }

    async fn find_build_by_hash_on<C>(db: &C, hash: &str) -> anyhow::Result<Option<Build>>
    where
        C: sea_orm::ConnectionTrait,
    {
        Ok(BuildEntity::find()
            .filter(crate::build::Column::ManifestHash.eq(hash))
            .one(db)
            .await?)
    }

    #[instrument(skip(self))]
    pub async fn update_build_status(
        &self,
        build_id: Uuid,
        status: BuildStatus,
        stage: Option<BuildStage>,
        progress: Option<i32>,
    ) -> anyhow::Result<()> {
        let updated = self
            .db
            .transaction::<_, (BuildStatus, Build), sea_orm::DbErr>(|txn| {
                let status = status.clone();
                let stage = stage.clone();
                Box::pin(async move {
                    let build = BuildEntity::find_by_id(build_id)
                        .one(txn)
                        .await?
                        .ok_or_else(|| {
                            sea_orm::DbErr::Custom(format!("build {build_id} not found"))
                        })?;
                    if build.is_final() {
                        return Err(sea_orm::DbErr::Custom(format!(
                            "build {build_id} is already final"
                        )));
                    }
                    if !matches!(
                        (&build.status, &status),
                        (
                            BuildStatus::Queued,
                            BuildStatus::Running | BuildStatus::Cancelled
                        ) | (
                            BuildStatus::Running,
                            BuildStatus::Running | BuildStatus::Success | BuildStatus::Cancelled
                        )
                    ) {
                        return Err(sea_orm::DbErr::Custom(format!(
                            "invalid status transition for build {build_id}"
                        )));
                    }

                    let now = Utc::now();
                    let previous_status = build.status.clone();
                    let mut update = BuildEntity::update_many()
                        .col_expr(
                            crate::build::Column::Status,
                            sea_orm::sea_query::Expr::value(status.clone()),
                        )
                        .col_expr(
                            crate::build::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now),
                        )
                        .filter(crate::build::Column::Id.eq(build_id))
                        // A concurrent terminal transition must never be overwritten.
                        .filter(crate::build::Column::Status.eq(previous_status.clone()));
                    if let Some(stage) = stage {
                        update = update.col_expr(
                            crate::build::Column::Stage,
                            sea_orm::sea_query::Expr::value(stage),
                        );
                    }
                    if let Some(progress) = progress {
                        update = update.col_expr(
                            crate::build::Column::Progress,
                            sea_orm::sea_query::Expr::value(progress),
                        );
                    }
                    if status == BuildStatus::Running && build.started_at.is_none() {
                        update = update.col_expr(
                            crate::build::Column::StartedAt,
                            sea_orm::sea_query::Expr::value(Some(now)),
                        );
                    }
                    if status.is_final() {
                        update = update.col_expr(
                            crate::build::Column::FinishedAt,
                            sea_orm::sea_query::Expr::value(Some(now)),
                        );
                    }
                    if update.exec(txn).await?.rows_affected != 1 {
                        return Err(sea_orm::DbErr::Custom(format!(
                            "build {build_id} changed during status update"
                        )));
                    }
                    let updated = BuildEntity::find_by_id(build_id)
                        .one(txn)
                        .await?
                        .ok_or_else(|| {
                            sea_orm::DbErr::Custom(format!(
                                "build {build_id} disappeared during status update"
                            ))
                        })?;
                    Ok((previous_status, updated))
                })
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to update build status: {e}"))?;

        let (previous_status, updated) = updated;
        let event = match status {
            BuildStatus::Running if previous_status != BuildStatus::Running => {
                BuildEvent::BuildStarted {
                    build_id,
                    stage: updated.stage.clone(),
                    progress: updated.progress,
                }
            }
            BuildStatus::Running => BuildEvent::BuildProgress {
                build_id,
                stage: updated.stage.clone(),
                progress: updated.progress,
            },
            BuildStatus::Success => BuildEvent::BuildCompleted { build_id },
            BuildStatus::Cancelled => BuildEvent::BuildCancelled {
                build_id,
                stage: updated.stage.clone(),
                progress: updated.progress,
            },
            BuildStatus::Queued | BuildStatus::Failed => return Ok(()),
        };

        self.event_publisher.publish(event).await?;

        Ok(())
    }

    pub async fn fail_build(&self, build_id: Uuid, err_msg: String) -> anyhow::Result<()> {
        let updated = self
            .db
            .transaction::<_, Option<Build>, sea_orm::DbErr>(|txn| {
                let err_msg = err_msg.clone();
                Box::pin(async move {
                    let build = BuildEntity::find_by_id(build_id)
                        .one(txn)
                        .await?
                        .ok_or_else(|| {
                            sea_orm::DbErr::Custom(format!("build {build_id} not found"))
                        })?;

                    if build.is_final() {
                        return Ok(None);
                    }

                    let now = Utc::now();
                    let update = BuildEntity::update_many()
                        .col_expr(
                            crate::build::Column::Status,
                            sea_orm::sea_query::Expr::value(BuildStatus::Failed),
                        )
                        .col_expr(
                            crate::build::Column::ErrorMessage,
                            sea_orm::sea_query::Expr::value(Some(err_msg)),
                        )
                        .col_expr(
                            crate::build::Column::FinishedAt,
                            sea_orm::sea_query::Expr::value(Some(now)),
                        )
                        .col_expr(
                            crate::build::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now),
                        )
                        .filter(crate::build::Column::Id.eq(build_id))
                        .filter(crate::build::Column::Status.eq(build.status));
                    if update.exec(txn).await?.rows_affected != 1 {
                        return Err(sea_orm::DbErr::Custom(format!(
                            "build {build_id} changed during failure recording"
                        )));
                    }
                    let updated = BuildEntity::find_by_id(build_id)
                        .one(txn)
                        .await?
                        .ok_or_else(|| {
                            sea_orm::DbErr::Custom(format!(
                                "build {build_id} disappeared during failure recording"
                            ))
                        })?;
                    Ok(Some(updated))
                })
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to fail build: {e}"))?;

        if let Some(updated) = updated {
            self.event_publisher
                .publish(BuildEvent::BuildFailed {
                    build_id,
                    stage: updated.stage.clone(),
                    progress: updated.progress,
                    error: err_msg,
                })
                .await?;
            error!(build_id = %build_id, "Build failed");
        }

        Ok(())
    }
}
fn validate_history_page(limit: u64, offset: u64) -> anyhow::Result<()> {
    if limit == 0 || limit > MAX_HISTORY_PAGE_SIZE || offset > MAX_HISTORY_OFFSET {
        anyhow::bail!(
            "history query requires a limit between 1 and {MAX_HISTORY_PAGE_SIZE} and an offset not greater than {MAX_HISTORY_OFFSET}"
        );
    }
    Ok(())
}

fn compute_build_request_hash(request: &BuildRequest) -> String {
    hash_manifest_snapshot(&serde_json::json!({
        "manifest_snapshot": &request.manifest_snapshot,
        "artifact_identity": &request.artifact_identity,
        "profile": &request.profile,
        "execution_plan": &request.execution_plan,
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{compute_build_request_hash, validate_history_page};
    use crate::{BuildExecutionPlan, BuildRequest, BuildRuntimeMode, DeploymentProfile};

    #[test]
    fn build_request_hash_changes_for_each_runtime_mode() {
        let snapshot = serde_json::json!({
            "modules": {"catalog": {"version": "1.0.0"}},
            "profile": "default"
        });
        let request = |runtime_mode| BuildRequest {
            manifest_ref: "platform_state:1".to_string(),
            manifest_revision: 1,
            manifest_snapshot: snapshot.clone(),
            artifact_identity: "distribution_hash".to_string(),
            requested_by: "test".to_string(),
            reason: None,
            modules_delta: "test".to_string(),
            modules: HashMap::new(),
            profile: DeploymentProfile::HeadlessApi,
            execution_plan: BuildExecutionPlan {
                runtime_mode,
                cargo_package: "rustok-server".to_string(),
                cargo_profile: "release".to_string(),
                cargo_target: None,
                cargo_no_default_features: false,
                cargo_features: Vec::new(),
                cargo_command: "cargo build -p rustok-server --release".to_string(),
                admin_build: None,
                storefront_build: None,
            },
        };

        assert_ne!(
            compute_build_request_hash(&request(BuildRuntimeMode::Api)),
            compute_build_request_hash(&request(BuildRuntimeMode::Worker)),
        );
    }

    #[tokio::test]
    async fn new_build_result_matches_the_persisted_model_and_projection() {
        use sea_orm::{ConnectionTrait, Database, EntityTrait, Schema};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("test database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(crate::build::Entity)))
            .await
            .expect("create builds table");
        let request = BuildRequest {
            manifest_ref: "platform_state:7".to_string(),
            manifest_revision: 7,
            manifest_snapshot: serde_json::json!({"modules": {}}),
            artifact_identity: "distribution".to_string(),
            requested_by: "operator".to_string(),
            reason: Some("install module".to_string()),
            modules_delta: "add catalog".to_string(),
            modules: HashMap::new(),
            profile: DeploymentProfile::HeadlessApi,
            execution_plan: BuildExecutionPlan {
                runtime_mode: BuildRuntimeMode::Api,
                cargo_package: "rustok-server".to_string(),
                cargo_profile: "release".to_string(),
                cargo_target: Some("x86_64-unknown-linux-gnu".to_string()),
                cargo_no_default_features: false,
                cargo_features: vec!["mod-catalog".to_string()],
                cargo_command: "cargo build -p rustok-server --release".to_string(),
                admin_build: None,
                storefront_build: None,
            },
        };
        let (created, is_new) =
            super::BuildService::request_build_on_connection(&db, request.clone())
                .await
                .expect("enqueue build");
        assert!(is_new);
        let stored = crate::build::Entity::find_by_id(created.id)
            .one(&db)
            .await
            .expect("read build")
            .expect("build exists");
        assert_eq!(created, stored);
        assert_eq!(created.reason, request.reason);
        let plan = crate::parse_execution_plan(created.id, created.modules_delta.as_ref())
            .expect("returned build has its execution plan");
        assert_eq!(plan, request.execution_plan);
        let snapshot = crate::build_snapshot(&created);
        assert_eq!(snapshot.reason.as_deref(), Some("install module"));
        assert_eq!(snapshot.modules_delta, "add catalog");
        assert_eq!(
            snapshot.build_command.as_deref(),
            Some("cargo build -p rustok-server --release")
        );
        assert_eq!(snapshot.build_features, vec!["mod-catalog".to_string()]);
        assert_eq!(
            snapshot.build_target.as_deref(),
            Some("x86_64-unknown-linux-gnu")
        );
    }

    #[test]
    fn history_page_rejects_unbounded_queries() {
        assert!(validate_history_page(1, 0).is_ok());
        assert!(validate_history_page(100, 1_000_000).is_ok());
        assert!(validate_history_page(0, 0).is_err());
        assert!(validate_history_page(101, 0).is_err());
        assert!(validate_history_page(1, 1_000_001).is_err());
    }
}
