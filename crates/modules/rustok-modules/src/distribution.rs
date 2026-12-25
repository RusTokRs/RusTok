//! Immutable static distribution composition and build-intent ownership.
//!
//! Every change replaces the complete reviewed native-module selection and
//! queues a new distribution build. This service never edits the running
//! process, the active runtime composition, or a Cargo manifest.

use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement,
    TransactionTrait,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleStaticPromotionError,
    ModuleStaticPromotionStatus,
    data::uuid_from_row,
    installation::valid_digest,
    promotion::{
        digest_json, load_platform_build_evidence, load_promotion, normalize_native_entry_type,
        valid_cargo_package, valid_cas_source_reference, valid_reference,
        validate_promotion_review,
    },
};

const DISTRIBUTION_STATE_ID: &str = "current";
const MAX_DISTRIBUTION_ITEMS: usize = 256;
const MAX_RUNNER_ID_BYTES: usize = 128;
const MAX_FAILURE_CODE_BYTES: usize = 128;
const MAX_FAILURE_DETAIL_BYTES: usize = 2_000;
const DISTRIBUTION_LEASE_SECONDS: i64 = 300;
const DISTRIBUTION_HEARTBEAT_SECONDS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionBuildStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionPreparationSource {
    Built,
    SignedBootstrap,
}

impl ModuleStaticDistributionPreparationSource {
    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionError> {
        match value {
            "built" => Ok(Self::Built),
            "signed_bootstrap" => Ok(Self::SignedBootstrap),
            _ => Err(ModuleStaticDistributionError::Store(
                "static distribution preparation source is invalid".to_string(),
            )),
        }
    }
}

impl ModuleStaticDistributionBuildStatus {
    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionError> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(ModuleStaticDistributionError::Store(
                "static distribution build status is invalid".to_string(),
            )),
        }
    }
}

/// The only executor class admitted into a trusted native distribution.
///
/// This value is persisted and participates in the immutable composition
/// digest so runtime consumers never infer native execution from a package or
/// source layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionExecutorMode {
    StaticNative,
}

impl ModuleStaticDistributionExecutorMode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::StaticNative => "static_native",
        }
    }

    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionError> {
        match value {
            "static_native" => Ok(Self::StaticNative),
            _ => Err(ModuleStaticDistributionError::Store(
                "static distribution executor mode is invalid".to_string(),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionSelection {
    pub promotion_id: Uuid,
    pub expected_promotion_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBuildCommand {
    pub expected_distribution_revision: u64,
    pub platform_source_reference: String,
    pub platform_source_digest: String,
    pub toolchain_digest: String,
    pub build_target: String,
    pub selections: Vec<ModuleStaticDistributionSelection>,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionItem {
    pub promotion_id: Uuid,
    pub promotion_revision: u64,
    pub release_id: String,
    pub module_slug: String,
    pub module_version: String,
    pub cargo_package: String,
    pub entry_type: String,
    pub source_reference: String,
    pub source_digest: String,
    pub dependency_lock_digest: String,
    pub executor_mode: ModuleStaticDistributionExecutorMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBuild {
    pub distribution_build_id: Uuid,
    pub predecessor_build_id: Option<Uuid>,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub platform_source_reference: String,
    pub platform_source_digest: String,
    pub toolchain_digest: String,
    pub build_target: String,
    pub preparation_source: ModuleStaticDistributionPreparationSource,
    pub bootstrap_receipt_digest: Option<String>,
    pub status: ModuleStaticDistributionBuildStatus,
    pub requested_by: Uuid,
    pub attempt_count: u32,
    pub active_claim_id: Option<Uuid>,
    pub claimed_by: Option<String>,
    pub result: Option<ModuleStaticDistributionBuildEvidence>,
    pub failure: Option<ModuleStaticDistributionFailure>,
    pub completion_digest: Option<String>,
    pub items: Vec<ModuleStaticDistributionItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionFailure {
    pub code: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBuildReceipt {
    pub distribution_build_id: Uuid,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionState {
    pub revision: u64,
    pub current_build_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionClaimCommand {
    pub runner_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionHeartbeatCommand {
    pub claim_id: Uuid,
    pub runner_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBuildEvidence {
    pub bundle_reference: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    pub roles: Vec<ModuleStaticDistributionRoleArtifact>,
    pub sbom_reference: String,
    pub sbom_digest: String,
    pub provenance_reference: String,
    pub provenance_digest: String,
    pub signature_reference: String,
    pub signature_digest: String,
    pub test_evidence_reference: String,
    pub test_evidence_digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionRole {
    Monolith,
    Api,
    AdminSsr,
    StorefrontSsr,
    Worker,
    Registry,
}

impl ModuleStaticDistributionRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Monolith => "monolith",
            Self::Api => "api",
            Self::AdminSsr => "admin_ssr",
            Self::StorefrontSsr => "storefront_ssr",
            Self::Worker => "worker",
            Self::Registry => "registry",
        }
    }

    const fn ordinal(self) -> u8 {
        match self {
            Self::Monolith => 0,
            Self::Api => 1,
            Self::AdminSsr => 2,
            Self::StorefrontSsr => 3,
            Self::Worker => 4,
            Self::Registry => 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionRoleArtifact {
    pub role: ModuleStaticDistributionRole,
    pub artifact_digest: String,
}

impl ModuleStaticDistributionBuildEvidence {
    pub fn role_set_digest(
        roles: &[ModuleStaticDistributionRoleArtifact],
    ) -> Result<String, ModuleStaticDistributionError> {
        digest_json(&roles).map_err(|error| ModuleStaticDistributionError::Store(error.to_string()))
    }

    pub fn validate(&self) -> Result<(), ModuleStaticDistributionError> {
        if !valid_reference(&self.bundle_reference)
            || !valid_digest(&self.bundle_root_digest)
            || !valid_digest(&self.role_set_digest)
            || self.roles.is_empty()
            || self.roles.len() > 6
        {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        let mut seen = HashSet::with_capacity(self.roles.len());
        let mut previous = None;
        for role in &self.roles {
            if !valid_digest(&role.artifact_digest)
                || !seen.insert(role.role)
                || previous.is_some_and(|value| value >= role.role.ordinal())
            {
                return Err(ModuleStaticDistributionError::InvalidCommand);
            }
            previous = Some(role.role.ordinal());
        }
        if Self::role_set_digest(&self.roles)? != self.role_set_digest {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ModuleStaticDistributionCompletionOutcome {
    Succeeded {
        evidence: Box<ModuleStaticDistributionBuildEvidence>,
    },
    Failed {
        failure_code: String,
        failure_detail: String,
    },
    Cancelled {
        failure_code: String,
        failure_detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionCompletionCommand {
    pub claim_id: Uuid,
    pub runner_id: String,
    pub distribution_build_id: Uuid,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub outcome: ModuleStaticDistributionCompletionOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionWorkItem {
    pub claim_id: Uuid,
    pub attempt_number: u32,
    pub lease_expires_at: DateTime<Utc>,
    pub build: ModuleStaticDistributionBuild,
}

impl ModuleStaticDistributionWorkItem {
    /// Revalidates the complete immutable claim before it crosses into build
    /// tooling. Transport adapters and executors must call this instead of
    /// trusting deserialized work-item fields.
    pub fn validate(&self) -> Result<(), ModuleStaticDistributionError> {
        let build = &self.build;
        if self.claim_id.is_nil()
            || self.attempt_number == 0
            || build.distribution_build_id.is_nil()
            || build
                .predecessor_build_id
                .is_some_and(|predecessor| predecessor.is_nil())
            || build.composition_revision == 0
            || !valid_digest(&build.composition_digest)
            || !valid_cas_source_reference(
                &build.platform_source_reference,
                &build.platform_source_digest,
            )
            || !valid_digest(&build.toolchain_digest)
            || build.build_target.trim().is_empty()
            || build.build_target.trim() != build.build_target
            || build.build_target.len() > 128
            || build.build_target.chars().any(char::is_control)
            || build.preparation_source != ModuleStaticDistributionPreparationSource::Built
            || build.bootstrap_receipt_digest.is_some()
            || build.status != ModuleStaticDistributionBuildStatus::Running
            || build.requested_by.is_nil()
            || build.attempt_count != self.attempt_number
            || build.active_claim_id != Some(self.claim_id)
            || build.result.is_some()
            || build.failure.is_some()
            || build.completion_digest.is_some()
            || build.items.len() > MAX_DISTRIBUTION_ITEMS
        {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        validate_runner_id(
            build
                .claimed_by
                .as_deref()
                .ok_or(ModuleStaticDistributionError::InvalidCommand)?,
        )?;
        for item in &build.items {
            if item.promotion_id.is_nil()
                || item.promotion_revision == 0
                || !valid_reference(&item.release_id)
                || !crate::is_valid_static_module_slug(&item.module_slug)
                || Version::parse(&item.module_version).is_err()
                || !valid_cargo_package(&item.cargo_package)
                || normalize_native_entry_type(&item.entry_type).as_deref()
                    != Some(item.entry_type.as_str())
                || !valid_cas_source_reference(&item.source_reference, &item.source_digest)
                || !valid_digest(&item.dependency_lock_digest)
                || item.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
            {
                return Err(ModuleStaticDistributionError::InvalidCommand);
            }
        }
        if build
            .items
            .windows(2)
            .any(|pair| pair[0].module_slug >= pair[1].module_slug)
        {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        let expected_digest = module_static_distribution_composition_digest(
            &build.platform_source_reference,
            &build.platform_source_digest,
            &build.toolchain_digest,
            &build.build_target,
            &build.items,
        )?;
        if build.composition_digest != expected_digest {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionHeartbeatReceipt {
    pub claim_id: Uuid,
    pub lease_expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionCompletionReceipt {
    pub distribution_build_id: Uuid,
    pub status: ModuleStaticDistributionBuildStatus,
    pub created: bool,
}

/// Remote execution boundary for one already claimed immutable distribution
/// build. Implementations run outside the control plane and return only a
/// terminal outcome; they cannot mutate owner state directly.
#[async_trait]
pub trait ModuleStaticDistributionExecutor: Send + Sync {
    async fn execute(
        &self,
        work_item: ModuleStaticDistributionWorkItem,
    ) -> Result<ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionExecutorError>;
}

/// Worker-owned readiness probe used by authenticated transports. Readiness is
/// true only after the deployment-specific CI executor validates its runtime,
/// credentials, and pinned toolchain configuration.
pub trait ModuleStaticDistributionExecutorReadiness: Send + Sync {
    fn is_ready(&self) -> bool;
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModuleStaticDistributionExecutorError {
    #[error("static distribution executor transport failed: {0}")]
    Transport(String),
    #[error("static distribution executor rejected the immutable work item: {0}")]
    Rejected(String),
}

#[derive(Serialize)]
struct CompositionDigestInput<'a> {
    platform_source_reference: &'a str,
    platform_source_digest: &'a str,
    toolchain_digest: &'a str,
    build_target: &'a str,
    items: &'a [ModuleStaticDistributionItem],
}

pub fn module_static_distribution_composition_digest(
    platform_source_reference: &str,
    platform_source_digest: &str,
    toolchain_digest: &str,
    build_target: &str,
    items: &[ModuleStaticDistributionItem],
) -> Result<String, ModuleStaticDistributionError> {
    digest_json(&CompositionDigestInput {
        platform_source_reference,
        platform_source_digest,
        toolchain_digest,
        build_target,
        items,
    })
    .map_err(promotion_error)
}

#[async_trait]
pub trait ModuleStaticDistributionAuthorizer: Send + Sync {
    async fn authorize_build(
        &self,
        command: &ModuleStaticDistributionBuildCommand,
    ) -> Result<(), ModuleStaticDistributionError>;
}

#[async_trait]
pub trait ModuleStaticDistributionWorkerAuthorizer: Send + Sync {
    async fn authorize_claim(
        &self,
        command: &ModuleStaticDistributionClaimCommand,
    ) -> Result<(), ModuleStaticDistributionError>;

    async fn authorize_heartbeat(
        &self,
        command: &ModuleStaticDistributionHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionError>;

    async fn authorize_completion(
        &self,
        command: &ModuleStaticDistributionCompletionCommand,
    ) -> Result<(), ModuleStaticDistributionError>;
}

#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionService<A> {
    db: DatabaseConnection,
    authorizer: A,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A> SeaOrmModuleStaticDistributionService<A>
where
    A: ModuleStaticDistributionAuthorizer,
{
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            authorizer,
            infrastructure,
        }
    }

    /// Queues a build for one complete immutable static distribution snapshot.
    /// Empty selection is allowed only after an earlier snapshot exists, which
    /// represents removal of every reviewed native module in a new build.
    pub async fn queue_build(
        &self,
        command: ModuleStaticDistributionBuildCommand,
    ) -> Result<ModuleStaticDistributionBuildReceipt, ModuleStaticDistributionError> {
        validate_command(&command)?;
        self.authorizer.authorize_build(&command).await?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let transaction = self.db.begin().await.map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        if let Some(receipt) = reserve_operation(
            &transaction,
            command.context.idempotency_key,
            &request_digest,
            &command.context,
        )
        .await?
        {
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }

        let (current_revision, predecessor_build_id) =
            lock_distribution_state(&transaction).await?;
        if current_revision != command.expected_distribution_revision {
            return Err(ModuleStaticDistributionError::RevisionConflict {
                expected: command.expected_distribution_revision,
                current: current_revision,
            });
        }
        if current_revision == 0 && command.selections.is_empty() {
            return Err(ModuleStaticDistributionError::EmptyInitialComposition);
        }

        let mut items = Vec::with_capacity(command.selections.len());
        for selection in &command.selections {
            let promotion = load_promotion(&transaction, selection.promotion_id)
                .await
                .map_err(promotion_load_error)?;
            if promotion.status != ModuleStaticPromotionStatus::Approved
                || promotion.revision != selection.expected_promotion_revision
            {
                return Err(ModuleStaticDistributionError::PromotionNotApproved);
            }
            validate_promotion_review(&transaction, &promotion)
                .await
                .map_err(promotion_evidence_error)?;
            let pinned = load_platform_build_evidence(&transaction, &promotion.release_id)
                .await
                .map_err(promotion_evidence_error)?;
            if pinned.publish_request_id != promotion.publish_request_id
                || pinned.module_slug != promotion.module_slug
                || pinned.module_version != promotion.module_version
                || pinned.cargo_package != promotion.cargo_package
                || pinned.entry_type != promotion.entry_type
                || pinned.source_reference != promotion.source_reference
                || pinned.source_digest != promotion.source_digest
                || pinned.dependency_lock_digest != promotion.dependency_lock_digest
            {
                return Err(ModuleStaticDistributionError::PromotionEvidenceChanged);
            }
            items.push(ModuleStaticDistributionItem {
                promotion_id: promotion.promotion_id,
                promotion_revision: promotion.revision,
                release_id: promotion.release_id,
                module_slug: promotion.module_slug,
                module_version: promotion.module_version,
                cargo_package: promotion.cargo_package,
                entry_type: promotion.entry_type,
                source_reference: promotion.source_reference,
                source_digest: promotion.source_digest,
                dependency_lock_digest: promotion.dependency_lock_digest,
                executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
            });
        }
        items.sort_by(|left, right| {
            left.module_slug
                .cmp(&right.module_slug)
                .then_with(|| left.promotion_id.cmp(&right.promotion_id))
        });
        if items
            .windows(2)
            .any(|pair| pair[0].module_slug == pair[1].module_slug)
        {
            return Err(ModuleStaticDistributionError::DuplicateModuleSelection);
        }
        let composition_digest = module_static_distribution_composition_digest(
            &command.platform_source_reference,
            &command.platform_source_digest,
            &command.toolchain_digest,
            &command.build_target,
            &items,
        )?;
        if let Some(predecessor_build_id) = predecessor_build_id {
            let predecessor_digest =
                load_composition_digest(&transaction, predecessor_build_id).await?;
            if predecessor_digest == composition_digest {
                return Err(ModuleStaticDistributionError::NoCompositionChange);
            }
        }
        let composition_revision = current_revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionError::RevisionOverflow)?;
        let distribution_build_id = self.infrastructure.new_id();
        insert_build(
            &transaction,
            BuildInsert {
                distribution_build_id,
                predecessor_build_id,
                composition_revision,
                composition_digest: &composition_digest,
                platform_source_reference: &command.platform_source_reference,
                platform_source_digest: &command.platform_source_digest,
                toolchain_digest: &command.toolchain_digest,
                build_target: &command.build_target,
                actor_id: command.context.actor_id,
                items: &items,
            },
        )
        .await?;
        advance_distribution_state(
            &transaction,
            current_revision,
            composition_revision,
            distribution_build_id,
        )
        .await?;
        complete_operation(
            &transaction,
            command.context.idempotency_key,
            distribution_build_id,
            composition_revision,
            &composition_digest,
        )
        .await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleStaticDistributionBuildQueued {
                        distribution_build_id,
                        predecessor_build_id,
                        composition_revision,
                        composition_digest: composition_digest.clone(),
                        selected_promotions: u32::try_from(items.len())
                            .map_err(|_| ModuleStaticDistributionError::TooManySelections)?,
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionBuildReceipt {
            distribution_build_id,
            composition_revision,
            composition_digest,
            created: true,
        })
    }

    pub async fn load_build(
        &self,
        distribution_build_id: Uuid,
    ) -> Result<ModuleStaticDistributionBuild, ModuleStaticDistributionError> {
        if distribution_build_id.is_nil() {
            return Err(ModuleStaticDistributionError::InvalidCommand);
        }
        load_build(&self.db, distribution_build_id).await
    }

    pub async fn current_state(
        &self,
    ) -> Result<ModuleStaticDistributionState, ModuleStaticDistributionError> {
        load_distribution_state(&self.db, false).await
    }
}

#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionWorkerService<A> {
    db: DatabaseConnection,
    authorizer: A,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A> SeaOrmModuleStaticDistributionWorkerService<A>
where
    A: ModuleStaticDistributionWorkerAuthorizer,
{
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            authorizer,
            infrastructure,
        }
    }

    pub async fn claim_next(
        &self,
        command: ModuleStaticDistributionClaimCommand,
    ) -> Result<Option<ModuleStaticDistributionWorkItem>, ModuleStaticDistributionError> {
        validate_runner_id(&command.runner_id)?;
        self.authorizer.authorize_claim(&command).await?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        let Some(candidate) = lock_next_build_candidate(&transaction).await? else {
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        if candidate.status == ModuleStaticDistributionBuildStatus::Running {
            let claim_id = candidate
                .active_claim_id
                .ok_or(ModuleStaticDistributionError::ClaimConflict)?;
            // Build is locked by candidate selection. Admit the exact
            // attempt before deciding whether the former lease expired.
            let build = lock_claimed_build(&transaction, candidate.distribution_build_id).await?;
            let attempt = lock_attempt(&transaction, claim_id).await?;
            let previous_deadline = validate_running_pair(
                candidate.distribution_build_id,
                claim_id,
                &attempt.runner_id,
                &build,
                &attempt,
            )?;
            if previous_deadline > distribution_lease_now(&transaction).await? {
                return Err(ModuleStaticDistributionError::ClaimConflict);
            }
            expire_active_attempt(&transaction, claim_id).await?;
        }
        let now = distribution_lease_now(&transaction).await?;
        let lease_expires_at = now
            .checked_add_signed(Duration::seconds(DISTRIBUTION_LEASE_SECONDS))
            .ok_or(ModuleStaticDistributionError::LeaseOverflow)?;
        let attempt_number = candidate
            .attempt_count
            .checked_add(1)
            .filter(|&attempt| i32::try_from(attempt).is_ok())
            .ok_or(ModuleStaticDistributionError::AttemptOverflow)?;
        let claim_id = self.infrastructure.new_id();
        claim_build(
            &transaction,
            &candidate,
            claim_id,
            attempt_number,
            &command.runner_id,
            now,
            lease_expires_at,
        )
        .await?;
        let build = load_build(&transaction, candidate.distribution_build_id).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope(
                    None,
                    None,
                    DomainEvent::ModuleStaticDistributionBuildClaimed {
                        distribution_build_id: candidate.distribution_build_id,
                        claim_id,
                        attempt_number,
                        runner_id: command.runner_id,
                        reclaimed_expired_lease: candidate.status
                            == ModuleStaticDistributionBuildStatus::Running,
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        transaction.commit().await.map_err(store_error)?;
        Ok(Some(ModuleStaticDistributionWorkItem {
            claim_id,
            attempt_number,
            lease_expires_at,
            build,
        }))
    }

    pub async fn heartbeat(
        &self,
        command: ModuleStaticDistributionHeartbeatCommand,
    ) -> Result<ModuleStaticDistributionHeartbeatReceipt, ModuleStaticDistributionError> {
        validate_heartbeat_command(&command)?;
        self.authorizer.authorize_heartbeat(&command).await?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        let lease_expires_at = heartbeat_claim(&transaction, &command).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionHeartbeatReceipt {
            claim_id: command.claim_id,
            lease_expires_at,
        })
    }

    pub async fn complete(
        &self,
        command: ModuleStaticDistributionCompletionCommand,
    ) -> Result<ModuleStaticDistributionCompletionReceipt, ModuleStaticDistributionError> {
        validate_completion_command(&command)?;
        self.authorizer.authorize_completion(&command).await?;
        let completion_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        let build = lock_claimed_build(&transaction, command.distribution_build_id).await?;
        if build.active_claim_id != Some(command.claim_id)
            || build.claimed_by.as_deref() != Some(command.runner_id.as_str())
            || build.composition_revision != command.composition_revision
            || build.composition_digest != command.composition_digest
        {
            return Err(ModuleStaticDistributionError::ClaimConflict);
        }
        let attempt = lock_attempt(&transaction, command.claim_id).await?;
        if attempt.runner_id != command.runner_id
            || attempt.distribution_build_id != command.distribution_build_id
        {
            return Err(ModuleStaticDistributionError::ClaimConflict);
        }
        if attempt.status != "running" {
            if matches!(
                attempt.status.as_str(),
                "succeeded" | "failed" | "cancelled"
            ) && attempt.completion_digest.as_deref() == Some(completion_digest.as_str())
                && build.status == attempt.status
                && build.completion_digest.as_deref() == Some(completion_digest.as_str())
                && build.lease_expires_at.is_none()
                && build.attempt_count == attempt.attempt_number
            {
                let build = load_build(&transaction, command.distribution_build_id).await?;
                transaction.commit().await.map_err(store_error)?;
                return Ok(ModuleStaticDistributionCompletionReceipt {
                    distribution_build_id: command.distribution_build_id,
                    status: build.status,
                    created: false,
                });
            }
            return Err(if attempt.status == "lease_expired" {
                ModuleStaticDistributionError::LeaseExpired
            } else {
                ModuleStaticDistributionError::CompletionConflict
            });
        }
        let deadline = validate_running_pair(
            command.distribution_build_id,
            command.claim_id,
            &command.runner_id,
            &build,
            &attempt,
        )?;
        if deadline <= distribution_lease_now(&transaction).await? {
            return Err(ModuleStaticDistributionError::LeaseExpired);
        }
        let terminal = TerminalBuildFields::from_outcome(&command.outcome);
        complete_claim(&transaction, &command, &completion_digest, &terminal).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope(
                    None,
                    None,
                    DomainEvent::ModuleStaticDistributionBuildCompleted {
                        distribution_build_id: command.distribution_build_id,
                        claim_id: command.claim_id,
                        composition_revision: command.composition_revision,
                        composition_digest: command.composition_digest,
                        outcome: terminal.status.to_string(),
                        bundle_root_digest: terminal.bundle_root_digest.clone(),
                        role_set_digest: terminal.role_set_digest.clone(),
                        completion_digest: completion_digest.clone(),
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionCompletionReceipt {
            distribution_build_id: command.distribution_build_id,
            status: ModuleStaticDistributionBuildStatus::parse(terminal.status)?,
            created: true,
        })
    }

    /// Claims one queued build, delegates it through the external executor
    /// port, renews the owner lease while execution is in flight, and persists
    /// the returned terminal outcome. An executor/transport failure is not
    /// converted into a build failure; the lease expires so another runner can
    /// reclaim the immutable build.
    pub async fn dispatch_next<E>(
        &self,
        command: ModuleStaticDistributionClaimCommand,
        executor: &E,
    ) -> Result<Option<ModuleStaticDistributionCompletionReceipt>, ModuleStaticDistributionError>
    where
        E: ModuleStaticDistributionExecutor + ?Sized,
    {
        let runner_id = command.runner_id.clone();
        let Some(work_item) = self.claim_next(command).await? else {
            return Ok(None);
        };
        let claim_id = work_item.claim_id;
        let distribution_build_id = work_item.build.distribution_build_id;
        let composition_revision = work_item.build.composition_revision;
        let composition_digest = work_item.build.composition_digest.clone();
        let mut execution = Box::pin(executor.execute(work_item));

        let outcome = loop {
            tokio::select! {
                biased;
                result = &mut execution => break result?,
                _ = tokio::time::sleep(std::time::Duration::from_secs(
                    DISTRIBUTION_HEARTBEAT_SECONDS,
                )) => {
                    self.heartbeat(ModuleStaticDistributionHeartbeatCommand {
                        claim_id,
                        runner_id: runner_id.clone(),
                    }).await?;
                }
            }
        };

        self.complete(ModuleStaticDistributionCompletionCommand {
            claim_id,
            runner_id,
            distribution_build_id,
            composition_revision,
            composition_digest,
            outcome,
        })
        .await
        .map(Some)
    }
}

#[derive(Debug, Error)]
pub enum ModuleStaticDistributionError {
    #[error("static distribution command is invalid")]
    InvalidCommand,
    #[error("static distribution command was not authorized")]
    AuthorizationDenied,
    #[error("static distribution selection exceeds the bounded maximum")]
    TooManySelections,
    #[error("the initial static distribution cannot be empty")]
    EmptyInitialComposition,
    #[error("one module slug was selected more than once")]
    DuplicateModuleSelection,
    #[error("selected promotion is not approved at the expected revision")]
    PromotionNotApproved,
    #[error("selected promotion no longer matches its release/build evidence")]
    PromotionEvidenceChanged,
    #[error("static distribution composition is unchanged")]
    NoCompositionChange,
    #[error("static distribution revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("static distribution revision overflowed")]
    RevisionOverflow,
    #[error("static distribution build was not found")]
    BuildNotFound,
    #[error("static distribution idempotency key was reused for another command")]
    IdempotencyConflict,
    #[error("static distribution worker identity is invalid")]
    InvalidRunner,
    #[error("static distribution build claim was not found")]
    ClaimNotFound,
    #[error("static distribution build claim ownership or identity conflict")]
    ClaimConflict,
    #[error("static distribution build claim lease expired")]
    LeaseExpired,
    #[error("static distribution build completion conflicts with the persisted result")]
    CompletionConflict,
    #[error("static distribution build attempt counter overflowed")]
    AttemptOverflow,
    #[error("static distribution build lease timestamp overflowed")]
    LeaseOverflow,
    #[error(transparent)]
    Executor(#[from] ModuleStaticDistributionExecutorError),
    #[error("static distribution store error: {0}")]
    Store(String),
}

struct BuildCandidate {
    distribution_build_id: Uuid,
    status: ModuleStaticDistributionBuildStatus,
    active_claim_id: Option<Uuid>,
    attempt_count: u32,
}

struct AttemptRecord {
    distribution_build_id: Uuid,
    runner_id: String,
    status: String,
    completion_digest: Option<String>,
    attempt_number: u32,
    lease_expires_at: DateTime<Utc>,
    last_heartbeat_at: DateTime<Utc>,
}

struct ClaimedBuildRecord {
    active_claim_id: Option<Uuid>,
    claimed_by: Option<String>,
    composition_revision: u64,
    composition_digest: String,
    status: String,
    attempt_count: u32,
    completion_digest: Option<String>,
    lease_expires_at: Option<DateTime<Utc>>,
    last_heartbeat_at: Option<DateTime<Utc>>,
}

struct TerminalBuildFields {
    status: &'static str,
    bundle_reference: Option<String>,
    bundle_root_digest: Option<String>,
    role_set_digest: Option<String>,
    role_artifacts_json: Option<String>,
    sbom_reference: Option<String>,
    sbom_digest: Option<String>,
    provenance_reference: Option<String>,
    provenance_digest: Option<String>,
    signature_reference: Option<String>,
    signature_digest: Option<String>,
    test_evidence_reference: Option<String>,
    test_evidence_digest: Option<String>,
    failure_code: Option<String>,
    failure_detail: Option<String>,
}

impl TerminalBuildFields {
    fn from_outcome(outcome: &ModuleStaticDistributionCompletionOutcome) -> Self {
        match outcome {
            ModuleStaticDistributionCompletionOutcome::Succeeded { evidence } => Self {
                status: "succeeded",
                bundle_reference: Some(evidence.bundle_reference.clone()),
                bundle_root_digest: Some(evidence.bundle_root_digest.clone()),
                role_set_digest: Some(evidence.role_set_digest.clone()),
                role_artifacts_json: Some(
                    // INVARIANT: validated role artifacts contain only serializable fields
                    serde_json::to_string(&evidence.roles)
                        .expect("validated role artifacts must serialize"),
                ),
                sbom_reference: Some(evidence.sbom_reference.clone()),
                sbom_digest: Some(evidence.sbom_digest.clone()),
                provenance_reference: Some(evidence.provenance_reference.clone()),
                provenance_digest: Some(evidence.provenance_digest.clone()),
                signature_reference: Some(evidence.signature_reference.clone()),
                signature_digest: Some(evidence.signature_digest.clone()),
                test_evidence_reference: Some(evidence.test_evidence_reference.clone()),
                test_evidence_digest: Some(evidence.test_evidence_digest.clone()),
                failure_code: None,
                failure_detail: None,
            },
            ModuleStaticDistributionCompletionOutcome::Failed {
                failure_code,
                failure_detail,
            } => Self {
                status: "failed",
                bundle_reference: None,
                bundle_root_digest: None,
                role_set_digest: None,
                role_artifacts_json: None,
                sbom_reference: None,
                sbom_digest: None,
                provenance_reference: None,
                provenance_digest: None,
                signature_reference: None,
                signature_digest: None,
                test_evidence_reference: None,
                test_evidence_digest: None,
                failure_code: Some(failure_code.clone()),
                failure_detail: Some(failure_detail.clone()),
            },
            ModuleStaticDistributionCompletionOutcome::Cancelled {
                failure_code,
                failure_detail,
            } => Self {
                status: "cancelled",
                bundle_reference: None,
                bundle_root_digest: None,
                role_set_digest: None,
                role_artifacts_json: None,
                sbom_reference: None,
                sbom_digest: None,
                provenance_reference: None,
                provenance_digest: None,
                signature_reference: None,
                signature_digest: None,
                test_evidence_reference: None,
                test_evidence_digest: None,
                failure_code: Some(failure_code.clone()),
                failure_detail: Some(failure_detail.clone()),
            },
        }
    }
}

async fn distribution_lease_now(
    transaction: &DatabaseTransaction,
) -> Result<DateTime<Utc>, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT {} AS lease_now", backend.lease_now_sql()),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| store_error("database lease clock returned no row"))?;
    backend
        .datetime_from_row(&row, "lease_now")
        .map_err(store_error)
}

/// Build and attempt locks must already be held in this order. The records
/// are two views of one claim, not independent expiry authorities.
fn validate_running_pair(
    build_id: Uuid,
    claim_id: Uuid,
    runner: &str,
    build: &ClaimedBuildRecord,
    attempt: &AttemptRecord,
) -> Result<DateTime<Utc>, ModuleStaticDistributionError> {
    if build.active_claim_id != Some(claim_id)
        || build.claimed_by.as_deref() != Some(runner)
        || build.status != "running"
        || attempt.status != "running"
        || attempt.distribution_build_id != build_id
        || attempt.runner_id != runner
        || build.attempt_count != attempt.attempt_number
        || build.lease_expires_at != Some(attempt.lease_expires_at)
        || build
            .last_heartbeat_at
            .is_none_or(|heartbeat| heartbeat >= attempt.lease_expires_at)
        || attempt.last_heartbeat_at >= attempt.lease_expires_at
        || build.completion_digest.is_some()
        || attempt.completion_digest.is_some()
    {
        return Err(ModuleStaticDistributionError::ClaimConflict);
    }
    Ok(attempt.lease_expires_at)
}

async fn lock_next_build_candidate(
    transaction: &DatabaseTransaction,
) -> Result<Option<BuildCandidate>, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE SKIP LOCKED"
    } else {
        ""
    };
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!(
                "SELECT distribution_build_id, status, active_claim_id, attempt_count
                 FROM module_static_distribution_builds
                 WHERE status = 'queued'
                    OR (status = 'running' AND lease_expires_at <= {})
                 ORDER BY composition_revision, requested_at, distribution_build_id
                 LIMIT 1{lock}",
                backend.lease_now_sql(),
            ),
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| {
        Ok(BuildCandidate {
            distribution_build_id: uuid_from_row(&row, "distribution_build_id", backend)
                .map_err(store_error)?,
            status: ModuleStaticDistributionBuildStatus::parse(
                &row.try_get::<String>("", "status").map_err(store_error)?,
            )?,
            active_claim_id: optional_uuid_from_row(&row, "active_claim_id", backend)?,
            attempt_count: build_attempt_count(&row, backend)?,
        })
    })
    .transpose()
}

async fn expire_active_attempt(
    transaction: &DatabaseTransaction,
    claim_id: Uuid,
) -> Result<(), ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_attempts
                 SET status = 'lease_expired', completed_at = {}
                 WHERE claim_id = {} AND status = 'running' AND lease_expires_at <= {}",
                backend.lease_now_sql(),
                backend.placeholder(1),
                backend.lease_now_sql(),
            ),
            vec![backend.uuid_value(claim_id)],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::ClaimConflict);
    }
    Ok(())
}

async fn claim_build(
    transaction: &DatabaseTransaction,
    candidate: &BuildCandidate,
    claim_id: Uuid,
    attempt_number: u32,
    runner_id: &str,
    now: DateTime<Utc>,
    lease_expires_at: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let candidate_guard = match candidate.status {
        ModuleStaticDistributionBuildStatus::Queued => {
            "status = 'queued' AND active_claim_id IS NULL".to_string()
        }
        ModuleStaticDistributionBuildStatus::Running => format!(
            "status = 'running' AND active_claim_id = {} AND lease_expires_at <= {}",
            backend.placeholder(6),
            backend.lease_now_sql(),
        ),
        _ => return Err(ModuleStaticDistributionError::ClaimConflict),
    };
    let mut values = vec![
        backend.uuid_value(claim_id),
        runner_id.to_owned().into(),
        backend.datetime_value(lease_expires_at),
        i32::try_from(attempt_number)
            .map_err(|_| ModuleStaticDistributionError::AttemptOverflow)?
            .into(),
        backend.uuid_value(candidate.distribution_build_id),
    ];
    if let Some(active_claim_id) = candidate.active_claim_id {
        values.push(backend.uuid_value(active_claim_id));
    }
    let now_parameter = backend.placeholder(values.len() + 1);
    values.push(backend.datetime_value(now));
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_builds
                 SET status = 'running', active_claim_id = {}, claimed_by = {},
                     lease_expires_at = {}, last_heartbeat_at = {now_parameter}, attempt_count = {},
                     started_at = COALESCE(started_at, {now_parameter})
                 WHERE distribution_build_id = {} AND {candidate_guard}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
            ),
            values,
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::ClaimConflict);
    }
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_attempts
                 (claim_id, distribution_build_id, attempt_number, runner_id, status,
                  lease_expires_at, last_heartbeat_at, started_at)
                 VALUES ({}, {}, {}, {}, 'running', {}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(6),
            ),
            vec![
                backend.uuid_value(claim_id),
                backend.uuid_value(candidate.distribution_build_id),
                i32::try_from(attempt_number)
                    .map_err(|_| ModuleStaticDistributionError::AttemptOverflow)?
                    .into(),
                runner_id.to_owned().into(),
                backend.datetime_value(lease_expires_at),
                backend.datetime_value(now),
            ],
        ))
        .await
        .map_err(store_error)?;
    Ok(())
}

async fn heartbeat_claim(
    transaction: &DatabaseTransaction,
    command: &ModuleStaticDistributionHeartbeatCommand,
) -> Result<DateTime<Utc>, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    // Locate the attempt without taking its lock, then lock build -> attempt
    // in the same order as claim/reclaim and completion.
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(), format!("SELECT distribution_build_id FROM module_static_distribution_attempts WHERE claim_id = {}", backend.placeholder(1)),
        vec![backend.uuid_value(command.claim_id)],
    )).await.map_err(store_error)?.ok_or(ModuleStaticDistributionError::ClaimNotFound)?;
    let build_id = uuid_from_row(&row, "distribution_build_id", backend).map_err(store_error)?;
    let build = lock_claimed_build(transaction, build_id).await?;
    let attempt = lock_attempt(transaction, command.claim_id).await?;
    if build.active_claim_id != Some(command.claim_id)
        || build.status != "running"
        || attempt.status != "running"
    {
        return Err(
            classify_claim_failure(transaction, command.claim_id, &command.runner_id).await?,
        );
    }
    let old_deadline = validate_running_pair(
        build_id,
        command.claim_id,
        &command.runner_id,
        &build,
        &attempt,
    )?;
    let now = distribution_lease_now(transaction).await?;
    if old_deadline <= now {
        return Err(ModuleStaticDistributionError::LeaseExpired);
    }
    let new_deadline = old_deadline.max(
        now.checked_add_signed(Duration::seconds(DISTRIBUTION_LEASE_SECONDS))
            .ok_or(ModuleStaticDistributionError::LeaseOverflow)?,
    );
    let heartbeat_at = now.max(attempt.last_heartbeat_at).max(
        build
            .last_heartbeat_at
            .ok_or(ModuleStaticDistributionError::ClaimConflict)?,
    );
    let values = vec![
        backend.datetime_value(new_deadline),
        backend.datetime_value(heartbeat_at),
        backend.uuid_value(command.claim_id),
        command.runner_id.clone().into(),
        backend.uuid_value(build_id),
    ];
    let updated_build = transaction.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(), format!(
            "UPDATE module_static_distribution_builds SET lease_expires_at = {}, last_heartbeat_at = {} \
             WHERE active_claim_id = {} AND claimed_by = {} AND distribution_build_id = {} AND status = 'running' AND lease_expires_at > {}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.lease_now_sql(),
        ), values.clone(),
    )).await.map_err(store_error)?;
    if updated_build.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::LeaseExpired);
    }
    let updated_attempt = transaction.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(), format!(
            "UPDATE module_static_distribution_attempts SET lease_expires_at = {}, last_heartbeat_at = {} \
             WHERE claim_id = {} AND runner_id = {} AND distribution_build_id = {} AND status = 'running' AND lease_expires_at > {}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.lease_now_sql(),
        ), values,
    )).await.map_err(store_error)?;
    if updated_attempt.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::LeaseExpired);
    }
    Ok(new_deadline)
}

async fn classify_claim_failure(
    connection: &impl ConnectionTrait,
    claim_id: Uuid,
    runner_id: &str,
) -> Result<ModuleStaticDistributionError, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT runner_id, status FROM module_static_distribution_attempts WHERE claim_id = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(claim_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::ClaimNotFound)?;
    let stored_runner: String = row.try_get("", "runner_id").map_err(store_error)?;
    let status: String = row.try_get("", "status").map_err(store_error)?;
    Ok(if stored_runner != runner_id {
        ModuleStaticDistributionError::ClaimConflict
    } else if status == "running" || status == "lease_expired" {
        ModuleStaticDistributionError::LeaseExpired
    } else {
        ModuleStaticDistributionError::CompletionConflict
    })
}

async fn lock_attempt(
    transaction: &DatabaseTransaction,
    claim_id: Uuid,
) -> Result<AttemptRecord, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT distribution_build_id, runner_id, status, completion_digest, attempt_number, lease_expires_at, last_heartbeat_at
                 FROM module_static_distribution_attempts WHERE claim_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(claim_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::ClaimNotFound)?;
    Ok(AttemptRecord {
        distribution_build_id: uuid_from_row(&row, "distribution_build_id", backend)
            .map_err(store_error)?,
        runner_id: row.try_get("", "runner_id").map_err(store_error)?,
        status: row.try_get("", "status").map_err(store_error)?,
        completion_digest: row.try_get("", "completion_digest").map_err(store_error)?,
        attempt_number: u32::try_from(
            backend
                .int4_from_row(&row, "attempt_number")
                .map_err(store_error)?,
        )
        .map_err(|_| ModuleStaticDistributionError::AttemptOverflow)?,
        lease_expires_at: backend
            .datetime_from_row(&row, "lease_expires_at")
            .map_err(store_error)?,
        last_heartbeat_at: backend
            .datetime_from_row(&row, "last_heartbeat_at")
            .map_err(store_error)?,
    })
}

async fn lock_claimed_build(
    transaction: &DatabaseTransaction,
    distribution_build_id: Uuid,
) -> Result<ClaimedBuildRecord, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT active_claim_id, claimed_by, composition_revision, composition_digest, status, attempt_count, completion_digest, lease_expires_at, last_heartbeat_at
                 FROM module_static_distribution_builds WHERE distribution_build_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_build_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::BuildNotFound)?;
    Ok(ClaimedBuildRecord {
        active_claim_id: optional_uuid_from_row(&row, "active_claim_id", backend)?,
        claimed_by: row.try_get("", "claimed_by").map_err(store_error)?,
        composition_revision: positive_revision(&row, "composition_revision")?,
        composition_digest: row.try_get("", "composition_digest").map_err(store_error)?,
        status: row.try_get("", "status").map_err(store_error)?,
        attempt_count: build_attempt_count(&row, backend)?,
        completion_digest: row.try_get("", "completion_digest").map_err(store_error)?,
        lease_expires_at: backend
            .optional_datetime_from_row(&row, "lease_expires_at")
            .map_err(store_error)?,
        last_heartbeat_at: backend
            .optional_datetime_from_row(&row, "last_heartbeat_at")
            .map_err(store_error)?,
    })
}

async fn complete_claim(
    transaction: &DatabaseTransaction,
    command: &ModuleStaticDistributionCompletionCommand,
    completion_digest: &str,
    terminal: &TerminalBuildFields,
) -> Result<(), ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let terminal_values = || -> Vec<sea_orm::Value> {
        vec![
            terminal.status.into(),
            terminal.bundle_reference.clone().into(),
            terminal.bundle_root_digest.clone().into(),
            terminal.role_set_digest.clone().into(),
            terminal.role_artifacts_json.clone().into(),
            terminal.sbom_reference.clone().into(),
            terminal.sbom_digest.clone().into(),
            terminal.provenance_reference.clone().into(),
            terminal.provenance_digest.clone().into(),
            terminal.signature_reference.clone().into(),
            terminal.signature_digest.clone().into(),
            terminal.test_evidence_reference.clone().into(),
            terminal.test_evidence_digest.clone().into(),
            terminal.failure_code.clone().into(),
            terminal.failure_detail.clone().into(),
            completion_digest.to_owned().into(),
        ]
    };
    let mut attempt_values = terminal_values();
    attempt_values.extend([
        backend.uuid_value(command.claim_id),
        command.runner_id.clone().into(),
    ]);
    let updated_attempt = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_attempts
                 SET status = {}, bundle_reference = {}, bundle_root_digest = {},
                     role_set_digest = {}, role_artifacts_json = {}, sbom_reference = {},
                     sbom_digest = {}, provenance_reference = {}, provenance_digest = {},
                     signature_reference = {}, signature_digest = {}, test_evidence_reference = {},
                     test_evidence_digest = {}, failure_code = {}, failure_detail = {},
                     completion_digest = {}, completed_at = {}
                 WHERE claim_id = {} AND runner_id = {} AND status = 'running'
                   AND lease_expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
                backend.placeholder(13),
                backend.placeholder(14),
                backend.placeholder(15),
                backend.placeholder(16),
                backend.lease_now_sql(),
                backend.placeholder(17),
                backend.placeholder(18),
                backend.lease_now_sql(),
            ),
            attempt_values,
        ))
        .await
        .map_err(store_error)?;
    if updated_attempt.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::LeaseExpired);
    }
    let mut build_values = terminal_values();
    build_values.extend([
        backend.uuid_value(command.distribution_build_id),
        backend.uuid_value(command.claim_id),
        command.runner_id.clone().into(),
    ]);
    let updated_build = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_builds
                 SET status = {}, bundle_reference = {}, bundle_root_digest = {},
                     role_set_digest = {}, role_artifacts_json = {}, sbom_reference = {},
                     sbom_digest = {}, provenance_reference = {}, provenance_digest = {},
                     signature_reference = {}, signature_digest = {}, test_evidence_reference = {},
                     test_evidence_digest = {}, failure_code = {}, failure_detail = {},
                     completion_digest = {}, lease_expires_at = NULL, completed_at = {}
                 WHERE distribution_build_id = {} AND active_claim_id = {} AND claimed_by = {}
                   AND status = 'running' AND lease_expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
                backend.placeholder(13),
                backend.placeholder(14),
                backend.placeholder(15),
                backend.placeholder(16),
                backend.lease_now_sql(),
                backend.placeholder(17),
                backend.placeholder(18),
                backend.placeholder(19),
                backend.lease_now_sql(),
            ),
            build_values,
        ))
        .await
        .map_err(store_error)?;
    if updated_build.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::ClaimConflict);
    }
    Ok(())
}

pub(crate) struct BuildInsert<'a> {
    pub distribution_build_id: Uuid,
    pub predecessor_build_id: Option<Uuid>,
    pub composition_revision: u64,
    pub composition_digest: &'a str,
    pub platform_source_reference: &'a str,
    pub platform_source_digest: &'a str,
    pub toolchain_digest: &'a str,
    pub build_target: &'a str,
    pub actor_id: Uuid,
    pub items: &'a [ModuleStaticDistributionItem],
}

pub(crate) async fn insert_build(
    transaction: &DatabaseTransaction,
    build: BuildInsert<'_>,
) -> Result<(), ModuleStaticDistributionError> {
    let BuildInsert {
        distribution_build_id,
        predecessor_build_id,
        composition_revision,
        composition_digest,
        platform_source_reference,
        platform_source_digest,
        toolchain_digest,
        build_target,
        actor_id,
        items,
    } = build;
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_builds
                 (distribution_build_id, predecessor_build_id, composition_revision,
                  composition_digest, platform_source_reference, platform_source_digest,
                  toolchain_digest, build_target, preparation_source, status, requested_by, requested_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, 'built', 'queued', {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(distribution_build_id),
                backend.optional_uuid_value(predecessor_build_id),
                revision_value(composition_revision)?,
                composition_digest.to_owned().into(),
                platform_source_reference.to_owned().into(),
                platform_source_digest.to_owned().into(),
                toolchain_digest.to_owned().into(),
                build_target.to_owned().into(),
                backend.uuid_value(actor_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    for (ordinal, item) in items.iter().enumerate() {
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_static_distribution_items
                     (distribution_build_id, ordinal, promotion_id, promotion_revision,
                      release_id, module_slug, module_version, cargo_package, entry_type,
                      source_reference, source_digest, dependency_lock_digest, executor_mode)
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.placeholder(8),
                    backend.placeholder(9),
                    backend.placeholder(10),
                    backend.placeholder(11),
                    backend.placeholder(12),
                    backend.placeholder(13),
                ),
                vec![
                    backend.uuid_value(distribution_build_id),
                    i64::try_from(ordinal)
                        .map_err(|_| ModuleStaticDistributionError::TooManySelections)?
                        .into(),
                    backend.uuid_value(item.promotion_id),
                    revision_value(item.promotion_revision)?,
                    item.release_id.clone().into(),
                    item.module_slug.clone().into(),
                    item.module_version.clone().into(),
                    item.cargo_package.clone().into(),
                    item.entry_type.clone().into(),
                    item.source_reference.clone().into(),
                    item.source_digest.clone().into(),
                    item.dependency_lock_digest.clone().into(),
                    item.executor_mode.as_str().into(),
                ],
            ))
            .await
            .map_err(store_error)?;
    }
    Ok(())
}

async fn lock_distribution_state(
    transaction: &DatabaseTransaction,
) -> Result<(u64, Option<Uuid>), ModuleStaticDistributionError> {
    let state = load_distribution_state(transaction, true).await?;
    Ok((state.revision, state.current_build_id))
}

pub(crate) async fn load_distribution_state<C: ConnectionTrait>(
    connection: &C,
    lock_row: bool,
) -> Result<ModuleStaticDistributionState, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, current_build_id FROM module_static_distribution_state
                 WHERE state_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![DISTRIBUTION_STATE_ID.into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleStaticDistributionError::Store(
                "static distribution state is unavailable".to_string(),
            )
        })?;
    Ok(ModuleStaticDistributionState {
        revision: positive_or_zero_revision(&row, "revision")?,
        current_build_id: optional_uuid_from_row(&row, "current_build_id", backend)?,
    })
}

pub(crate) async fn advance_distribution_state(
    transaction: &DatabaseTransaction,
    expected_revision: u64,
    next_revision: u64,
    distribution_build_id: Uuid,
) -> Result<(), ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_state
                 SET revision = {}, current_build_id = {}, updated_at = {}
                 WHERE state_id = {} AND revision = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.now_sql(),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                revision_value(next_revision)?,
                backend.uuid_value(distribution_build_id),
                DISTRIBUTION_STATE_ID.into(),
                revision_value(expected_revision)?,
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        let current = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT revision FROM module_static_distribution_state WHERE state_id = {}",
                    backend.placeholder(1),
                ),
                vec![DISTRIBUTION_STATE_ID.into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or_else(|| {
                ModuleStaticDistributionError::Store(
                    "static distribution state is unavailable".to_string(),
                )
            })?;
        return Err(ModuleStaticDistributionError::RevisionConflict {
            expected: expected_revision,
            current: positive_or_zero_revision(&current, "revision")?,
        });
    }
    Ok(())
}

async fn load_composition_digest<C: ConnectionTrait>(
    connection: &C,
    distribution_build_id: Uuid,
) -> Result<String, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT composition_digest FROM module_static_distribution_builds
                 WHERE distribution_build_id = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_build_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::BuildNotFound)?
        .try_get("", "composition_digest")
        .map_err(store_error)
}

async fn reserve_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    request_digest: &str,
    context: &ModuleCommandContext,
) -> Result<Option<ModuleStaticDistributionBuildReceipt>, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_operations
                 (idempotency_key, request_digest, actor_id, trace_id, correlation_id, created_at)
                 VALUES ({}, {}, {}, {}, {}, {}) ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(idempotency_key),
                request_digest.to_owned().into(),
                backend.uuid_value(context.actor_id),
                context.trace_id.clone().into(),
                backend.uuid_value(context.correlation_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() == 1 {
        return Ok(None);
    }
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, actor_id, trace_id, correlation_id, distribution_build_id,
                        composition_revision, composition_digest,
                        (completed_at IS NOT NULL) AS completed
                 FROM module_static_distribution_operations WHERE idempotency_key = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(idempotency_key)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::IdempotencyConflict)?;
    let stored_digest: String = row.try_get("", "request_digest").map_err(store_error)?;
    let stored_actor = uuid_from_row(&row, "actor_id", backend).map_err(store_error)?;
    if stored_digest != request_digest || stored_actor != context.actor_id {
        return Err(ModuleStaticDistributionError::IdempotencyConflict);
    }
    replay_receipt(&row, backend).map(Some)
}

async fn complete_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    distribution_build_id: Uuid,
    composition_revision: u64,
    composition_digest: &str,
) -> Result<(), ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_operations
                 SET distribution_build_id = {}, composition_revision = {},
                     composition_digest = {}, completed_at = {}
                 WHERE idempotency_key = {} AND distribution_build_id IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.now_sql(),
                backend.placeholder(4),
            ),
            vec![
                backend.uuid_value(distribution_build_id),
                revision_value(composition_revision)?,
                composition_digest.to_owned().into(),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionError::IdempotencyConflict);
    }
    Ok(())
}

fn replay_receipt(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<ModuleStaticDistributionBuildReceipt, ModuleStaticDistributionError> {
    let distribution_build_id = optional_uuid_from_row(row, "distribution_build_id", backend)?
        .ok_or(ModuleStaticDistributionError::IdempotencyConflict)?;
    let composition_revision = optional_positive_revision(row, "composition_revision")?
        .ok_or(ModuleStaticDistributionError::IdempotencyConflict)?;
    let composition_digest: Option<String> =
        row.try_get("", "composition_digest").map_err(store_error)?;
    let completed = backend
        .bool_from_row(row, "completed")
        .map_err(store_error)?;
    if !completed {
        return Err(ModuleStaticDistributionError::IdempotencyConflict);
    }
    Ok(ModuleStaticDistributionBuildReceipt {
        distribution_build_id,
        composition_revision,
        composition_digest: composition_digest
            .ok_or(ModuleStaticDistributionError::IdempotencyConflict)?,
        created: false,
    })
}

pub(crate) async fn load_build<C: ConnectionTrait>(
    connection: &C,
    distribution_build_id: Uuid,
) -> Result<ModuleStaticDistributionBuild, ModuleStaticDistributionError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT distribution_build_id, predecessor_build_id, composition_revision,
                        composition_digest, platform_source_reference, platform_source_digest,
                        toolchain_digest, build_target, preparation_source,
                        bootstrap_receipt_digest, status, requested_by, attempt_count,
                        active_claim_id, claimed_by, bundle_reference, bundle_root_digest,
                        role_set_digest, role_artifacts_json,
                        sbom_reference, sbom_digest, provenance_reference, provenance_digest,
                        signature_reference, signature_digest, test_evidence_reference,
                        test_evidence_digest, failure_code, failure_detail, completion_digest
                 FROM module_static_distribution_builds WHERE distribution_build_id = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_build_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionError::BuildNotFound)?;
    let item_rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT promotion_id, promotion_revision, release_id, module_slug,
                        module_version, cargo_package, entry_type, source_reference, source_digest,
                        dependency_lock_digest, executor_mode
                 FROM module_static_distribution_items WHERE distribution_build_id = {}
                 ORDER BY ordinal",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_build_id)],
        ))
        .await
        .map_err(store_error)?;
    let items = item_rows
        .iter()
        .map(|item| item_from_row(item, backend))
        .collect::<Result<Vec<_>, _>>()?;
    let bundle_reference: Option<String> =
        row.try_get("", "bundle_reference").map_err(store_error)?;
    let bundle_root_digest: Option<String> =
        row.try_get("", "bundle_root_digest").map_err(store_error)?;
    let role_set_digest: Option<String> =
        row.try_get("", "role_set_digest").map_err(store_error)?;
    let role_artifacts_json: Option<String> = row
        .try_get("", "role_artifacts_json")
        .map_err(store_error)?;
    let result = match (
        bundle_reference,
        bundle_root_digest,
        role_set_digest,
        role_artifacts_json,
    ) {
        (
            Some(bundle_reference),
            Some(bundle_root_digest),
            Some(role_set_digest),
            Some(role_artifacts_json),
        ) => {
            let roles = serde_json::from_str(&role_artifacts_json).map_err(|error| {
                ModuleStaticDistributionError::Store(format!(
                    "static distribution role artifacts are invalid: {error}"
                ))
            })?;
            let evidence = ModuleStaticDistributionBuildEvidence {
                bundle_reference,
                bundle_root_digest,
                role_set_digest,
                roles,
                sbom_reference: required_optional_string(&row, "sbom_reference")?,
                sbom_digest: required_optional_string(&row, "sbom_digest")?,
                provenance_reference: required_optional_string(&row, "provenance_reference")?,
                provenance_digest: required_optional_string(&row, "provenance_digest")?,
                signature_reference: required_optional_string(&row, "signature_reference")?,
                signature_digest: required_optional_string(&row, "signature_digest")?,
                test_evidence_reference: required_optional_string(&row, "test_evidence_reference")?,
                test_evidence_digest: required_optional_string(&row, "test_evidence_digest")?,
            };
            evidence.validate().map_err(|_| {
                ModuleStaticDistributionError::Store(
                    "persisted static distribution bundle identity is invalid".to_string(),
                )
            })?;
            Some(evidence)
        }
        (None, None, None, None) => None,
        _ => {
            return Err(ModuleStaticDistributionError::Store(
                "static distribution result identity is incomplete".to_string(),
            ));
        }
    };
    let failure_code: Option<String> = row.try_get("", "failure_code").map_err(store_error)?;
    let failure_detail: Option<String> = row.try_get("", "failure_detail").map_err(store_error)?;
    let failure = match (failure_code, failure_detail) {
        (Some(code), Some(detail)) => Some(ModuleStaticDistributionFailure { code, detail }),
        (None, None) => None,
        _ => {
            return Err(ModuleStaticDistributionError::Store(
                "static distribution failure identity is incomplete".to_string(),
            ));
        }
    };
    Ok(ModuleStaticDistributionBuild {
        distribution_build_id: uuid_from_row(&row, "distribution_build_id", backend)
            .map_err(store_error)?,
        predecessor_build_id: optional_uuid_from_row(&row, "predecessor_build_id", backend)?,
        composition_revision: positive_revision(&row, "composition_revision")?,
        composition_digest: row.try_get("", "composition_digest").map_err(store_error)?,
        platform_source_reference: row
            .try_get("", "platform_source_reference")
            .map_err(store_error)?,
        platform_source_digest: row
            .try_get("", "platform_source_digest")
            .map_err(store_error)?,
        toolchain_digest: row.try_get("", "toolchain_digest").map_err(store_error)?,
        build_target: row.try_get("", "build_target").map_err(store_error)?,
        preparation_source: ModuleStaticDistributionPreparationSource::parse(
            &row.try_get::<String>("", "preparation_source")
                .map_err(store_error)?,
        )?,
        bootstrap_receipt_digest: row
            .try_get("", "bootstrap_receipt_digest")
            .map_err(store_error)?,
        status: ModuleStaticDistributionBuildStatus::parse(
            &row.try_get::<String>("", "status").map_err(store_error)?,
        )?,
        requested_by: uuid_from_row(&row, "requested_by", backend).map_err(store_error)?,
        attempt_count: build_attempt_count(&row, backend)?,
        active_claim_id: optional_uuid_from_row(&row, "active_claim_id", backend)?,
        claimed_by: row.try_get("", "claimed_by").map_err(store_error)?,
        result,
        failure,
        completion_digest: row.try_get("", "completion_digest").map_err(store_error)?,
        items,
    })
}

fn required_optional_string(
    row: &QueryResult,
    column: &str,
) -> Result<String, ModuleStaticDistributionError> {
    row.try_get::<Option<String>>("", column)
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleStaticDistributionError::Store(format!(
                "static distribution result column `{column}` is missing"
            ))
        })
}

fn item_from_row(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<ModuleStaticDistributionItem, ModuleStaticDistributionError> {
    Ok(ModuleStaticDistributionItem {
        promotion_id: uuid_from_row(row, "promotion_id", backend).map_err(store_error)?,
        promotion_revision: positive_revision(row, "promotion_revision")?,
        release_id: row.try_get("", "release_id").map_err(store_error)?,
        module_slug: row.try_get("", "module_slug").map_err(store_error)?,
        module_version: row.try_get("", "module_version").map_err(store_error)?,
        cargo_package: row.try_get("", "cargo_package").map_err(store_error)?,
        entry_type: row.try_get("", "entry_type").map_err(store_error)?,
        source_reference: row.try_get("", "source_reference").map_err(store_error)?,
        source_digest: row.try_get("", "source_digest").map_err(store_error)?,
        dependency_lock_digest: row
            .try_get("", "dependency_lock_digest")
            .map_err(store_error)?,
        executor_mode: ModuleStaticDistributionExecutorMode::parse(
            &row.try_get::<String>("", "executor_mode")
                .map_err(store_error)?,
        )?,
    })
}

fn validate_command(
    command: &ModuleStaticDistributionBuildCommand,
) -> Result<(), ModuleStaticDistributionError> {
    if command.context.validate().is_err()
        || command.context.tenant_id.is_some()
        || !valid_reference(&command.platform_source_reference)
        || !valid_cas_source_reference(
            &command.platform_source_reference,
            &command.platform_source_digest,
        )
        || !valid_digest(&command.platform_source_digest)
        || !valid_digest(&command.toolchain_digest)
        || command.build_target.trim().is_empty()
        || command.build_target.len() > 128
        || command.build_target.chars().any(char::is_control)
        || command.selections.len() > MAX_DISTRIBUTION_ITEMS
    {
        return Err(if command.selections.len() > MAX_DISTRIBUTION_ITEMS {
            ModuleStaticDistributionError::TooManySelections
        } else {
            ModuleStaticDistributionError::InvalidCommand
        });
    }
    let mut promotion_ids = HashSet::with_capacity(command.selections.len());
    if command.selections.iter().any(|selection| {
        selection.promotion_id.is_nil()
            || selection.expected_promotion_revision == 0
            || !promotion_ids.insert(selection.promotion_id)
    }) {
        return Err(ModuleStaticDistributionError::InvalidCommand);
    }
    Ok(())
}

fn validate_runner_id(runner_id: &str) -> Result<(), ModuleStaticDistributionError> {
    if runner_id.trim().is_empty()
        || runner_id.len() > MAX_RUNNER_ID_BYTES
        || runner_id.chars().any(char::is_control)
    {
        return Err(ModuleStaticDistributionError::InvalidRunner);
    }
    Ok(())
}

fn validate_heartbeat_command(
    command: &ModuleStaticDistributionHeartbeatCommand,
) -> Result<(), ModuleStaticDistributionError> {
    if command.claim_id.is_nil() {
        return Err(ModuleStaticDistributionError::InvalidCommand);
    }
    validate_runner_id(&command.runner_id)
}

fn validate_completion_command(
    command: &ModuleStaticDistributionCompletionCommand,
) -> Result<(), ModuleStaticDistributionError> {
    if command.claim_id.is_nil()
        || command.distribution_build_id.is_nil()
        || command.composition_revision == 0
        || !valid_digest(&command.composition_digest)
    {
        return Err(ModuleStaticDistributionError::InvalidCommand);
    }
    validate_runner_id(&command.runner_id)?;
    match &command.outcome {
        ModuleStaticDistributionCompletionOutcome::Succeeded { evidence } => {
            evidence.validate()?;
            for (reference, digest) in [
                (&evidence.sbom_reference, &evidence.sbom_digest),
                (&evidence.provenance_reference, &evidence.provenance_digest),
                (&evidence.signature_reference, &evidence.signature_digest),
                (
                    &evidence.test_evidence_reference,
                    &evidence.test_evidence_digest,
                ),
            ] {
                if !valid_reference(reference) || !valid_digest(digest) {
                    return Err(ModuleStaticDistributionError::InvalidCommand);
                }
            }
        }
        ModuleStaticDistributionCompletionOutcome::Failed {
            failure_code,
            failure_detail,
        }
        | ModuleStaticDistributionCompletionOutcome::Cancelled {
            failure_code,
            failure_detail,
        } => {
            if failure_code.trim().is_empty()
                || failure_code.len() > MAX_FAILURE_CODE_BYTES
                || failure_code.chars().any(char::is_control)
                || failure_detail.trim().is_empty()
                || failure_detail.len() > MAX_FAILURE_DETAIL_BYTES
                || failure_detail.chars().any(char::is_control)
            {
                return Err(ModuleStaticDistributionError::InvalidCommand);
            }
        }
    }
    Ok(())
}

fn optional_uuid_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleStaticDistributionError> {
    backend
        .optional_uuid_from_row(row, column)
        .map_err(store_error)
}

fn revision_value(value: u64) -> Result<sea_orm::Value, ModuleStaticDistributionError> {
    i64::try_from(value)
        .map(Into::into)
        .map_err(|_| ModuleStaticDistributionError::RevisionOverflow)
}

fn build_attempt_count(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<u32, ModuleStaticDistributionError> {
    let count = backend
        .int4_from_row(row, "attempt_count")
        .map_err(store_error)?;
    u32::try_from(count).map_err(|_| ModuleStaticDistributionError::AttemptOverflow)
}

fn positive_revision(
    row: &QueryResult,
    column: &str,
) -> Result<u64, ModuleStaticDistributionError> {
    optional_positive_revision(row, column)?
        .ok_or_else(|| ModuleStaticDistributionError::Store("revision is invalid".to_string()))
}

fn optional_positive_revision(
    row: &QueryResult,
    column: &str,
) -> Result<Option<u64>, ModuleStaticDistributionError> {
    let value: Option<i64> = row.try_get("", column).map_err(store_error)?;
    value
        .map(|value| {
            u64::try_from(value)
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| ModuleStaticDistributionError::Store("revision is invalid".into()))
        })
        .transpose()
}

fn positive_or_zero_revision(
    row: &QueryResult,
    column: &str,
) -> Result<u64, ModuleStaticDistributionError> {
    let value: i64 = row.try_get("", column).map_err(store_error)?;
    u64::try_from(value)
        .map_err(|_| ModuleStaticDistributionError::Store("revision is invalid".into()))
}

fn promotion_error(error: impl std::fmt::Display) -> ModuleStaticDistributionError {
    ModuleStaticDistributionError::Store(error.to_string())
}

fn promotion_load_error(error: ModuleStaticPromotionError) -> ModuleStaticDistributionError {
    match error {
        ModuleStaticPromotionError::Store(message) => ModuleStaticDistributionError::Store(message),
        _ => ModuleStaticDistributionError::PromotionNotApproved,
    }
}

fn promotion_evidence_error(error: ModuleStaticPromotionError) -> ModuleStaticDistributionError {
    match error {
        ModuleStaticPromotionError::Store(message) => ModuleStaticDistributionError::Store(message),
        _ => ModuleStaticDistributionError::PromotionEvidenceChanged,
    }
}

fn store_error(error: impl std::fmt::Display) -> ModuleStaticDistributionError {
    ModuleStaticDistributionError::Store(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: char) -> String {
        format!("sha256:{}", byte.to_string().repeat(64))
    }

    #[derive(Clone)]
    struct AllowedWorker;
    #[async_trait]
    impl ModuleStaticDistributionWorkerAuthorizer for AllowedWorker {
        async fn authorize_claim(
            &self,
            _: &ModuleStaticDistributionClaimCommand,
        ) -> Result<(), ModuleStaticDistributionError> {
            Ok(())
        }
        async fn authorize_heartbeat(
            &self,
            _: &ModuleStaticDistributionHeartbeatCommand,
        ) -> Result<(), ModuleStaticDistributionError> {
            Ok(())
        }
        async fn authorize_completion(
            &self,
            _: &ModuleStaticDistributionCompletionCommand,
        ) -> Result<(), ModuleStaticDistributionError> {
            Ok(())
        }
    }

    struct SkewedClock;
    impl crate::ControlPlaneClock for SkewedClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::parse_from_rfc3339("2000-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
        }
    }
    struct RandomIds;
    impl crate::ControlPlaneIdGenerator for RandomIds {
        fn new_id(&self) -> Uuid {
            Uuid::new_v4()
        }
    }

    fn worker(
        db: DatabaseConnection,
    ) -> SeaOrmModuleStaticDistributionWorkerService<AllowedWorker> {
        let infra = ControlPlaneInfrastructure::new(
            std::sync::Arc::new(SkewedClock),
            std::sync::Arc::new(RandomIds),
        )
        .with_transactional_event_writer(std::sync::Arc::new(
            rustok_events_embedded::DatabaseEventWriter::new(db.clone()),
        ));
        SeaOrmModuleStaticDistributionWorkerService::with_infrastructure(db, AllowedWorker, infra)
    }

    async fn seed_queued_build(db: &DatabaseConnection) -> Uuid {
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        db.execute_unprepared("CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY); CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY)").await.unwrap();
        let manager = SchemaManager::new(db);
        crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name().contains("000034_static_promotions"))
            .unwrap()
            .up(&manager)
            .await
            .unwrap();
        rustok_outbox::SysEventsMigration
            .up(&manager)
            .await
            .unwrap();
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        let build = Uuid::new_v4();
        let source = digest('b');
        db.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_static_distribution_builds (distribution_build_id, composition_revision, composition_digest, platform_source_reference, platform_source_digest, toolchain_digest, build_target, status, requested_by) VALUES ({}, 1, {}, {}, {}, {}, 'x86_64-unknown-linux-gnu', 'queued', {})",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6)),
            vec![backend.uuid_value(build), digest('a').into(), format!("cas://{source}").into(), source.into(), digest('c').into(), backend.uuid_value(Uuid::new_v4())],
        )).await.unwrap();
        build
    }

    fn failure_command(
        work: &ModuleStaticDistributionWorkItem,
    ) -> ModuleStaticDistributionCompletionCommand {
        ModuleStaticDistributionCompletionCommand {
            claim_id: work.claim_id,
            runner_id: "worker".into(),
            distribution_build_id: work.build.distribution_build_id,
            composition_revision: work.build.composition_revision,
            composition_digest: work.build.composition_digest.clone(),
            outcome: ModuleStaticDistributionCompletionOutcome::Failed {
                failure_code: "test_failure".into(),
                failure_detail: "test failure".into(),
            },
        }
    }

    async fn set_lease(
        db: &DatabaseConnection,
        work: &ModuleStaticDistributionWorkItem,
        deadline: DateTime<Utc>,
        heartbeat: DateTime<Utc>,
    ) {
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        for (table, column, id) in [
            (
                "module_static_distribution_builds",
                "distribution_build_id",
                work.build.distribution_build_id,
            ),
            (
                "module_static_distribution_attempts",
                "claim_id",
                work.claim_id,
            ),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE {table} SET lease_expires_at={},last_heartbeat_at={} WHERE {column}={}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3)
                ),
                vec![
                    backend.datetime_value(deadline),
                    backend.datetime_value(heartbeat),
                    backend.uuid_value(id),
                ],
            ))
            .await
            .unwrap();
        }
    }

    async fn read_pair(
        db: &DatabaseConnection,
        work: &ModuleStaticDistributionWorkItem,
    ) -> (ClaimedBuildRecord, AttemptRecord) {
        let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
        let build = lock_claimed_build(&tx, work.build.distribution_build_id)
            .await
            .unwrap();
        let attempt = lock_attempt(&tx, work.claim_id).await.unwrap();
        tx.commit().await.unwrap();
        (build, attempt)
    }

    #[tokio::test]
    async fn sqlite_distribution_lease_uses_database_clock_preserves_monotonic_renewal_and_reclaims_expiry()
     {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let build = seed_queued_build(&db).await;
        let worker = worker(db.clone());
        let work = worker
            .claim_next(ModuleStaticDistributionClaimCommand {
                runner_id: "worker".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.build.distribution_build_id, build);
        assert!(work.lease_expires_at > Utc::now());
        let (parent, attempt) = read_pair(&db, &work).await;
        assert_eq!(parent.lease_expires_at, Some(work.lease_expires_at));
        assert_eq!(attempt.lease_expires_at, work.lease_expires_at);
        let future = work.lease_expires_at + Duration::minutes(5);
        let prior_heartbeat = future - Duration::minutes(5);
        set_lease(&db, &work, future, prior_heartbeat).await;
        let renewed = worker
            .heartbeat(ModuleStaticDistributionHeartbeatCommand {
                claim_id: work.claim_id,
                runner_id: "worker".into(),
            })
            .await
            .unwrap();
        assert_eq!(renewed.lease_expires_at, future);
        let (parent, attempt) = read_pair(&db, &work).await;
        assert_eq!(parent.last_heartbeat_at, Some(prior_heartbeat));
        assert_eq!(attempt.last_heartbeat_at, prior_heartbeat);
        let expired = DateTime::parse_from_rfc3339("2001-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        set_lease(&db, &work, expired, expired - Duration::seconds(300)).await;
        assert!(matches!(
            worker
                .heartbeat(ModuleStaticDistributionHeartbeatCommand {
                    claim_id: work.claim_id,
                    runner_id: "worker".into()
                })
                .await,
            Err(ModuleStaticDistributionError::LeaseExpired)
        ));
        assert!(matches!(
            worker.complete(failure_command(&work)).await,
            Err(ModuleStaticDistributionError::LeaseExpired)
        ));
        let next = worker
            .claim_next(ModuleStaticDistributionClaimCommand {
                runner_id: "worker".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_ne!(work.claim_id, next.claim_id);
        assert_eq!(next.attempt_number, 2);
        assert!(
            worker
                .complete(failure_command(&next))
                .await
                .unwrap()
                .created
        );
        assert!(
            !worker
                .complete(failure_command(&next))
                .await
                .unwrap()
                .created
        );
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_distribution_heartbeat_and_completion_recheck_after_build_row_lock_wait() {
        use sea_orm::ConnectOptions;
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        async fn connection(url: &str) -> DatabaseConnection {
            let mut options = ConnectOptions::new(url);
            options
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            sea_orm::Database::connect(options).await.unwrap()
        }
        let admin = connection(&url).await;
        let replica = connection(&url).await;
        let monitor = connection(&url).await;
        let schema = format!("distribution_lease_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!(
                "CREATE SCHEMA {schema}; SET search_path TO {schema}"
            ))
            .await
            .unwrap();
        replica
            .execute_unprepared(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let build = seed_queued_build(&admin).await;
        let pid: i32 = replica
            .query_one_raw(Statement::from_string(
                sea_orm::DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let worker = worker(replica.clone());
        let work = worker
            .claim_next(ModuleStaticDistributionClaimCommand {
                runner_id: "worker".into(),
            })
            .await
            .unwrap()
            .unwrap();
        for completion in [false, true] {
            let tx = crate::backend::begin_fenced_transaction(&admin)
                .await
                .unwrap();
            let now = distribution_lease_now(&tx).await.unwrap();
            tx.commit().await.unwrap();
            set_lease(&admin, &work, now + Duration::seconds(2), now).await;
            let lock = crate::backend::begin_fenced_transaction(&admin)
                .await
                .unwrap();
            lock_claimed_build(&lock, build).await.unwrap();
            let task_worker = worker.clone();
            let task_work = work.clone();
            let task = tokio::spawn(async move {
                if completion {
                    matches!(
                        task_worker.complete(failure_command(&task_work)).await,
                        Err(ModuleStaticDistributionError::LeaseExpired)
                    )
                } else {
                    matches!(
                        task_worker
                            .heartbeat(ModuleStaticDistributionHeartbeatCommand {
                                claim_id: task_work.claim_id,
                                runner_id: "worker".into()
                            })
                            .await,
                        Err(ModuleStaticDistributionError::LeaseExpired)
                    )
                }
            });
            let mut blocked = false;
            for _ in 0..100 {
                let row=monitor.query_one_raw(Statement::from_sql_and_values(sea_orm::DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked",vec![pid.into()])).await.unwrap().unwrap();
                if row.try_get::<bool>("", "blocked").unwrap() {
                    blocked = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(blocked);
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
            lock.commit().await.unwrap();
            assert!(task.await.unwrap(), "expired command was not refused");
            let (parent, attempt) = read_pair(&admin, &work).await;
            assert_eq!(parent.status, "running");
            assert_eq!(attempt.status, "running");
            assert_eq!(parent.lease_expires_at, Some(attempt.lease_expires_at));
        }
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[test]
    fn duplicate_promotion_selection_is_rejected() {
        let promotion_id = Uuid::new_v4();
        let command = ModuleStaticDistributionBuildCommand {
            expected_distribution_revision: 1,
            platform_source_reference: format!("cas://sha256:{}", "a".repeat(64)),
            platform_source_digest: format!("sha256:{}", "a".repeat(64)),
            toolchain_digest: format!("sha256:{}", "b".repeat(64)),
            build_target: "x86_64-unknown-linux-gnu".to_string(),
            selections: vec![
                ModuleStaticDistributionSelection {
                    promotion_id,
                    expected_promotion_revision: 2,
                },
                ModuleStaticDistributionSelection {
                    promotion_id,
                    expected_promotion_revision: 2,
                },
            ],
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:static-distribution-build".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        assert!(matches!(
            validate_command(&command),
            Err(ModuleStaticDistributionError::InvalidCommand)
        ));
    }

    #[test]
    fn successful_completion_requires_signature_evidence() {
        let roles = vec![ModuleStaticDistributionRoleArtifact {
            role: ModuleStaticDistributionRole::Monolith,
            artifact_digest: digest('b'),
        }];
        let command = ModuleStaticDistributionCompletionCommand {
            claim_id: Uuid::new_v4(),
            runner_id: "distribution-worker".to_string(),
            distribution_build_id: Uuid::new_v4(),
            composition_revision: 2,
            composition_digest: digest('a'),
            outcome: ModuleStaticDistributionCompletionOutcome::Succeeded {
                evidence: Box::new(ModuleStaticDistributionBuildEvidence {
                    bundle_reference: "oci://distribution".to_string(),
                    bundle_root_digest: digest('b'),
                    role_set_digest: ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                        .unwrap(),
                    roles,
                    sbom_reference: "oci://distribution/sbom".to_string(),
                    sbom_digest: digest('c'),
                    provenance_reference: "oci://distribution/provenance".to_string(),
                    provenance_digest: digest('d'),
                    signature_reference: String::new(),
                    signature_digest: digest('e'),
                    test_evidence_reference: "evidence://distribution/tests".to_string(),
                    test_evidence_digest: digest('f'),
                }),
            },
        };
        assert!(matches!(
            validate_completion_command(&command),
            Err(ModuleStaticDistributionError::InvalidCommand)
        ));
    }
}
