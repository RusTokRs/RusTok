//! Signed fresh-target handoff into the static-distribution owner ledger.

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::installation::{sha256_digest, valid_digest};
use crate::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleStaticDistributionBuild,
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionBuildStatus,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionInstallBinding,
    ModuleStaticDistributionItem, ModuleStaticDistributionRelease,
    ModuleStaticDistributionReleaseAdmission,
    data::uuid_from_row,
    distribution::{
        advance_distribution_state, load_build, load_distribution_state,
        module_static_distribution_composition_digest,
    },
    distribution_release::{
        ModuleStaticDistributionReleaseError, ModuleStaticDistributionReleaseInsert,
        advance_release_state_optional, has_release_operation_subtype, insert_admission,
        insert_release, install_binding_from_release, load_current_install_release,
        load_release_state, try_reserve_release_idempotency_key, validate_admission,
    },
    promotion::{
        normalize_native_entry_type, valid_cargo_package, valid_cas_source_reference,
        valid_reference,
    },
};

pub const MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT: &str =
    "rustok.modules.static_distribution_bootstrap_receipt";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionBootstrapPreparation {
    pub composition_revision: u64,
    pub composition_digest: String,
    pub platform_source_reference: String,
    pub platform_source_digest: String,
    pub toolchain_digest: String,
    pub build_target: String,
    pub items: Vec<ModuleStaticDistributionItem>,
    pub evidence: ModuleStaticDistributionBuildEvidence,
    pub admission: ModuleStaticDistributionReleaseAdmission,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionBootstrapReceiptPayload {
    pub contract: String,
    pub preparation_id: Uuid,
    pub distribution_release_id: Uuid,
    pub host_composition_revision: String,
    pub host_composition_hash: String,
    pub preparation: ModuleStaticDistributionBootstrapPreparation,
    pub migration_plan_digest: String,
    pub data_contract_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionBootstrapReceipt {
    pub payload: ModuleStaticDistributionBootstrapReceiptPayload,
    /// Standard base64 encoding of the Ed25519 signature over canonical compact
    /// JSON bytes of `payload`.
    pub signature: String,
}

#[derive(Debug)]
pub struct VerifiedModuleStaticDistributionBootstrapReceipt {
    receipt: ModuleStaticDistributionBootstrapReceipt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBootstrapImportCommand {
    pub receipt: ModuleStaticDistributionBootstrapReceipt,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionBootstrapImportReceipt {
    pub preparation_id: Uuid,
    pub distribution_release_id: Uuid,
    pub release_revision: u64,
    pub receipt_digest: String,
    pub created: bool,
}

#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionBootstrapService {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
    public_key_base64: String,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModuleStaticDistributionBootstrapReceiptError {
    #[error("static-distribution bootstrap receipt is invalid")]
    Invalid,
    #[error("static-distribution bootstrap public key is invalid")]
    InvalidPublicKey,
    #[error("static-distribution bootstrap signature was rejected")]
    SignatureRejected,
    #[error("static-distribution bootstrap receipt is not yet valid")]
    NotYetValid,
    #[error("static-distribution bootstrap receipt has expired")]
    Expired,
    #[error("static-distribution bootstrap receipt serialization failed")]
    Serialization,
}

impl ModuleStaticDistributionBootstrapReceipt {
    pub fn verify(
        &self,
        public_key_base64: &str,
        now: DateTime<Utc>,
    ) -> Result<(), ModuleStaticDistributionBootstrapReceiptError> {
        self.validate_content()?;
        self.validate_time(now)?;
        self.verify_signature(public_key_base64)
    }

    fn validate_time(
        &self,
        now: DateTime<Utc>,
    ) -> Result<(), ModuleStaticDistributionBootstrapReceiptError> {
        if self.payload.issued_at > now {
            return Err(ModuleStaticDistributionBootstrapReceiptError::NotYetValid);
        }
        if self.payload.expires_at <= now {
            return Err(ModuleStaticDistributionBootstrapReceiptError::Expired);
        }
        Ok(())
    }

    fn verify_signed_content(
        &self,
        public_key_base64: &str,
    ) -> Result<(), ModuleStaticDistributionBootstrapReceiptError> {
        self.validate_content()?;
        self.verify_signature(public_key_base64)
    }

    fn verify_signature(
        &self,
        public_key_base64: &str,
    ) -> Result<(), ModuleStaticDistributionBootstrapReceiptError> {
        let public_key = decode_fixed::<32>(public_key_base64)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::InvalidPublicKey)?;
        if sha256_digest(&public_key) != self.payload.signer_key_digest {
            return Err(ModuleStaticDistributionBootstrapReceiptError::InvalidPublicKey);
        }
        let verifying_key = VerifyingKey::from_bytes(&public_key)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::InvalidPublicKey)?;
        let signature = decode_fixed::<64>(&self.signature)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Invalid)?;
        let signature = Signature::from_bytes(&signature);
        let payload = rustok_api::manifest_hash::canonical_json_bytes(&self.payload)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Serialization)?;
        verifying_key
            .verify_strict(&payload, &signature)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::SignatureRejected)
    }

    pub fn verify_owned(
        self,
        public_key_base64: &str,
        now: DateTime<Utc>,
    ) -> Result<
        VerifiedModuleStaticDistributionBootstrapReceipt,
        ModuleStaticDistributionBootstrapReceiptError,
    > {
        self.verify(public_key_base64, now)?;
        Ok(VerifiedModuleStaticDistributionBootstrapReceipt { receipt: self })
    }

    pub fn digest(&self) -> Result<String, ModuleStaticDistributionBootstrapReceiptError> {
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(self)
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Serialization)?;
        Ok(sha256_digest(&bytes))
    }

    pub(crate) fn validate_content(
        &self,
    ) -> Result<(), ModuleStaticDistributionBootstrapReceiptError> {
        let payload = &self.payload;
        let preparation = &payload.preparation;
        if payload.contract != MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT
            || payload.preparation_id.is_nil()
            || payload.distribution_release_id.is_nil()
            || payload.host_composition_revision.trim().is_empty()
            || payload.host_composition_revision.trim() != payload.host_composition_revision
            || payload.host_composition_revision.len() > 128
            || payload
                .host_composition_revision
                .chars()
                .any(char::is_control)
            || !valid_hex_digest(&payload.host_composition_hash)
            || preparation.composition_revision != 1
            || !valid_digest(&preparation.composition_digest)
            || !valid_cas_source_reference(
                &preparation.platform_source_reference,
                &preparation.platform_source_digest,
            )
            || !valid_digest(&preparation.toolchain_digest)
            || !valid_reference(&preparation.build_target)
            || preparation.build_target.trim() != preparation.build_target
            || preparation.build_target.len() > 128
            || preparation.items.len() > 256
            || !valid_digest(&payload.migration_plan_digest)
            || !valid_digest(&payload.data_contract_digest)
            || !valid_digest(&payload.signer_key_digest)
            || payload.expires_at <= payload.issued_at
            || self.signature.trim().is_empty()
            || self.signature.trim() != self.signature
            || self.signature.len() > 128
        {
            return Err(ModuleStaticDistributionBootstrapReceiptError::Invalid);
        }
        for item in &preparation.items {
            if item.promotion_id.is_nil()
                || item.promotion_revision == 0
                || i64::try_from(item.promotion_revision).is_err()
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
                return Err(ModuleStaticDistributionBootstrapReceiptError::Invalid);
            }
        }
        if preparation
            .items
            .windows(2)
            .any(|pair| pair[0].module_slug >= pair[1].module_slug)
        {
            return Err(ModuleStaticDistributionBootstrapReceiptError::Invalid);
        }
        preparation
            .evidence
            .validate()
            .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Invalid)?;
        validate_admission(
            &preparation.admission,
            &preparation.admission.policy_revision,
        )
        .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Invalid)?;
        let composition_digest = module_static_distribution_composition_digest(
            &preparation.platform_source_reference,
            &preparation.platform_source_digest,
            &preparation.toolchain_digest,
            &preparation.build_target,
            &preparation.items,
        )
        .map_err(|_| ModuleStaticDistributionBootstrapReceiptError::Invalid)?;
        if composition_digest != preparation.composition_digest {
            return Err(ModuleStaticDistributionBootstrapReceiptError::Invalid);
        }
        Ok(())
    }
}

impl VerifiedModuleStaticDistributionBootstrapReceipt {
    pub fn payload(&self) -> &ModuleStaticDistributionBootstrapReceiptPayload {
        &self.receipt.payload
    }

    pub fn into_receipt(self) -> ModuleStaticDistributionBootstrapReceipt {
        self.receipt
    }
}

impl SeaOrmModuleStaticDistributionBootstrapService {
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
        public_key_base64: String,
    ) -> Self {
        Self {
            db,
            infrastructure,
            public_key_base64,
        }
    }

    /// Read back the exact already imported first-install receipt from the
    /// sole owner ledger. The existing installer records the instance UUID
    /// as the admitting/requesting actor. Neither a signed JSON document nor
    /// a matching artifact digest alone proves this target has imported it.
    /// This operation never imports, activates, or grants a rollout.
    pub async fn resolve_imported_install_binding(
        &self,
        receipt: &ModuleStaticDistributionBootstrapReceipt,
        instance_id: Uuid,
    ) -> Result<ModuleStaticDistributionInstallBinding, ModuleStaticDistributionReleaseError> {
        if instance_id.is_nil() {
            return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
        }
        receipt
            .verify_signed_content(&self.public_key_base64)
            .map_err(|_| ModuleStaticDistributionReleaseError::VerificationDenied)?;
        let receipt_digest = receipt
            .digest()
            .map_err(|_| ModuleStaticDistributionReleaseError::VerificationDenied)?;
        let payload = &receipt.payload;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        // Same state-lock order as the existing import writer, and the same
        // current-release selection as the ordinary installer binding.
        let state = load_distribution_state(&tx, true)
            .await
            .map_err(distribution_error)?;
        let release = load_current_install_release(&tx, payload.distribution_release_id).await?;
        verify_bootstrap_time(&tx, receipt).await?;
        let build = load_build(&tx, payload.preparation_id)
            .await
            .map_err(distribution_error)?;
        if state.revision != payload.preparation.composition_revision
            || state.current_build_id != Some(payload.preparation_id)
            || !matches_imported_preparation(
                &release,
                &build,
                payload,
                &receipt_digest,
                instance_id,
            )
        {
            return Err(ModuleStaticDistributionReleaseError::InstallReleaseNotCurrent);
        }
        let binding = install_binding_from_release(&release);
        verify_bootstrap_time(&tx, receipt).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(binding)
    }

    /// Imports exactly one platform-signed base preparation into an empty
    /// fresh-target owner ledger. The signature is revalidated here even when
    /// an installer host already verified it.
    pub async fn import(
        &self,
        command: ModuleStaticDistributionBootstrapImportCommand,
    ) -> Result<ModuleStaticDistributionBootstrapImportReceipt, ModuleStaticDistributionReleaseError>
    {
        if command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || self.public_key_base64.trim().is_empty()
            || self.public_key_base64.trim() != self.public_key_base64
        {
            return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
        }
        command
            .receipt
            .verify_signed_content(&self.public_key_base64)
            .map_err(|_| ModuleStaticDistributionReleaseError::VerificationDenied)?;
        let receipt_digest = command
            .receipt
            .digest()
            .map_err(|_| ModuleStaticDistributionReleaseError::VerificationDenied)?;
        let request_digest = bootstrap_import_request_digest(
            &receipt_digest,
            &self.public_key_base64,
            &command.context,
        )?;
        // Signed content is checked before locks; the owner database clock
        // is sampled after both state locks (including concurrent exact
        // replay) and again before committing the fresh ledger.
        let payload = &command.receipt.payload;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        let created = try_reserve_release_idempotency_key(
            &transaction,
            "bootstrap_import",
            &command.context,
            &request_digest,
        )
        .await?;
        let distribution_state = load_distribution_state(&transaction, true)
            .await
            .map_err(distribution_error)?;
        let release_state = load_release_state(&transaction, true).await?;
        let admitted_at = verify_bootstrap_time(&transaction, &command.receipt).await?;
        if !created {
            let replay = load_bootstrap_import_operation(
                &transaction,
                &command.context,
                &request_digest,
                payload,
                &receipt_digest,
                &distribution_state,
                &release_state,
            )
            .await?
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?;
            verify_bootstrap_time(&transaction, &command.receipt).await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(replay);
        }
        if distribution_state.revision != 0
            || distribution_state.current_build_id.is_some()
            || release_state.revision != 0
            || release_state.active_release_id.is_some()
        {
            return Err(ModuleStaticDistributionReleaseError::BootstrapLedgerNotFresh);
        }

        insert_bootstrap_preparation(
            &transaction,
            payload,
            &receipt_digest,
            command.context.actor_id,
            admitted_at,
        )
        .await?;
        insert_release(
            &transaction,
            ModuleStaticDistributionReleaseInsert {
                distribution_release_id: payload.distribution_release_id,
                predecessor_release_id: None,
                release_revision: 1,
                actor_id: command.context.actor_id,
                admitted_at,
                distribution_build_id: payload.preparation_id,
                composition_revision: payload.preparation.composition_revision,
                composition_digest: &payload.preparation.composition_digest,
                evidence: &payload.preparation.evidence,
            },
        )
        .await?;
        insert_admission(
            &transaction,
            self.infrastructure.new_id(),
            payload.distribution_release_id,
            &payload.preparation.admission,
            admitted_at,
        )
        .await?;
        advance_distribution_state(
            &transaction,
            0,
            payload.preparation.composition_revision,
            payload.preparation_id,
        )
        .await
        .map_err(distribution_error)?;
        advance_release_state_optional(&transaction, 0, 1, None).await?;
        verify_bootstrap_time(&transaction, &command.receipt).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionBootstrapImportReceipt {
            preparation_id: payload.preparation_id,
            distribution_release_id: payload.distribution_release_id,
            release_revision: 1,
            receipt_digest,
            created: true,
        })
    }
}

async fn verify_bootstrap_time(
    transaction: &DatabaseTransaction,
    receipt: &ModuleStaticDistributionBootstrapReceipt,
) -> Result<DateTime<Utc>, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT {} AS checked_at", backend.lease_now_sql()),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| store_error("bootstrap database clock returned no row"))?;
    let now = backend
        .datetime_from_row(&row, "checked_at")
        .map_err(store_error)?;
    receipt
        .validate_time(now)
        .map_err(|_| ModuleStaticDistributionReleaseError::VerificationDenied)?;
    Ok(now)
}

async fn insert_bootstrap_preparation(
    transaction: &DatabaseTransaction,
    payload: &ModuleStaticDistributionBootstrapReceiptPayload,
    receipt_digest: &str,
    actor_id: Uuid,
    completed_at: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let preparation = &payload.preparation;
    let role_artifacts_json = serde_json::to_string(&preparation.evidence.roles)
        .map_err(|error| ModuleStaticDistributionReleaseError::Store(error.to_string()))?;
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_builds
                 (distribution_build_id, predecessor_build_id, composition_revision,
                  composition_digest, platform_source_reference, platform_source_digest,
                  toolchain_digest, build_target, preparation_source, bootstrap_receipt_digest,
                  status, requested_by, requested_at, attempt_count,
                  bundle_reference, bundle_root_digest, role_set_digest, role_artifacts_json,
                  sbom_reference, sbom_digest, provenance_reference, provenance_digest,
                  signature_reference, signature_digest, test_evidence_reference,
                  test_evidence_digest, completion_digest, completed_at)
                 VALUES ({}, NULL, {}, {}, {}, {}, {}, {}, 'signed_bootstrap', {},
                         'succeeded', {}, {}, 0, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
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
                backend.placeholder(17),
                backend.placeholder(18),
                backend.placeholder(19),
                backend.placeholder(20),
                backend.placeholder(21),
                backend.placeholder(22),
                backend.placeholder(23),
                backend.placeholder(24),
            ),
            vec![
                backend.uuid_value(payload.preparation_id),
                revision_value(preparation.composition_revision)?,
                preparation.composition_digest.clone().into(),
                preparation.platform_source_reference.clone().into(),
                preparation.platform_source_digest.clone().into(),
                preparation.toolchain_digest.clone().into(),
                preparation.build_target.clone().into(),
                receipt_digest.to_owned().into(),
                backend.uuid_value(actor_id),
                backend.datetime_value(completed_at),
                preparation.evidence.bundle_reference.clone().into(),
                preparation.evidence.bundle_root_digest.clone().into(),
                preparation.evidence.role_set_digest.clone().into(),
                role_artifacts_json.into(),
                preparation.evidence.sbom_reference.clone().into(),
                preparation.evidence.sbom_digest.clone().into(),
                preparation.evidence.provenance_reference.clone().into(),
                preparation.evidence.provenance_digest.clone().into(),
                preparation.evidence.signature_reference.clone().into(),
                preparation.evidence.signature_digest.clone().into(),
                preparation.evidence.test_evidence_reference.clone().into(),
                preparation.evidence.test_evidence_digest.clone().into(),
                receipt_digest.to_owned().into(),
                backend.datetime_value(completed_at),
            ],
        ))
        .await
        .map_err(store_error)?;
    for (ordinal, item) in preparation.items.iter().enumerate() {
        insert_bootstrap_item(transaction, payload.preparation_id, ordinal, item).await?;
    }
    Ok(())
}

async fn insert_bootstrap_item(
    transaction: &DatabaseTransaction,
    preparation_id: Uuid,
    ordinal: usize,
    item: &ModuleStaticDistributionItem,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_items
                 (distribution_build_id, ordinal, promotion_id, promotion_revision, release_id,
                  module_slug, module_version, cargo_package, entry_type, source_reference,
                  source_digest, dependency_lock_digest, executor_mode)
                 VALUES ({})",
                (1..=13)
                    .map(|index| backend.placeholder(index))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            vec![
                backend.uuid_value(preparation_id),
                i64::try_from(ordinal)
                    .map_err(|_| ModuleStaticDistributionReleaseError::InvalidCommand)?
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
    Ok(())
}

fn bootstrap_import_request_digest(
    receipt_digest: &str,
    public_key_base64: &str,
    context: &ModuleCommandContext,
) -> Result<String, ModuleStaticDistributionReleaseError> {
    #[derive(Serialize)]
    struct Request<'a> {
        receipt_digest: &'a str,
        public_key_base64: &'a str,
        actor_id: Uuid,
    }
    rustok_api::manifest_hash::hash_manifest(&Request {
        receipt_digest,
        public_key_base64,
        actor_id: context.actor_id,
    })
    .map(|digest| format!("sha256:{digest}"))
    .map_err(store_error)
}

async fn load_bootstrap_import_operation<C: ConnectionTrait>(
    connection: &C,
    context: &ModuleCommandContext,
    request_digest: &str,
    payload: &ModuleStaticDistributionBootstrapReceiptPayload,
    receipt_digest: &str,
    distribution_state: &crate::ModuleStaticDistributionState,
    release_state: &crate::ModuleStaticDistributionReleaseState,
) -> Result<
    Option<ModuleStaticDistributionBootstrapImportReceipt>,
    ModuleStaticDistributionReleaseError,
> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation_kind, request_digest, actor_id, trace_id, correlation_id
                 FROM module_static_distribution_release_idempotency_keys
                 WHERE idempotency_key = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(context.idempotency_key)],
        ))
        .await
        .map_err(store_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let operation_kind: String = row.try_get("", "operation_kind").map_err(store_error)?;
    let stored_digest: String = row.try_get("", "request_digest").map_err(store_error)?;
    let stored_actor = uuid_from_row(&row, "actor_id", backend).map_err(store_error)?;
    let stored_context = ModuleCommandContext {
        actor_id: stored_actor,
        tenant_id: None,
        trace_id: row.try_get("", "trace_id").map_err(store_error)?,
        correlation_id: uuid_from_row(&row, "correlation_id", backend).map_err(store_error)?,
        idempotency_key: context.idempotency_key,
    };
    if has_release_operation_subtype(connection, context.idempotency_key).await? {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    if operation_kind != "bootstrap_import"
        || stored_digest != request_digest
        || stored_context.tenant_id.is_some()
        || stored_context.validate().is_err()
        || stored_context.actor_id != context.actor_id
    {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    if release_state.revision != 1
        || release_state.active_release_id.is_some()
        || distribution_state.revision != payload.preparation.composition_revision
        || distribution_state.current_build_id != Some(payload.preparation_id)
    {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    let release = crate::distribution_release::load_release_record(
        connection,
        payload.distribution_release_id,
        false,
    )
    .await?;
    let build = load_build(connection, payload.preparation_id)
        .await
        .map_err(distribution_error)?;
    // A coincident identifier or status is not a receipt for these signed
    // bytes. Observe the exact durable preparation, release and admission.
    if release.status != crate::ModuleStaticDistributionReleaseStatus::Admitted
        || !matches_imported_preparation(
            &release,
            &build,
            payload,
            receipt_digest,
            context.actor_id,
        )
    {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(Some(ModuleStaticDistributionBootstrapImportReceipt {
        preparation_id: payload.preparation_id,
        distribution_release_id: payload.distribution_release_id,
        release_revision: 1,
        receipt_digest: receipt_digest.to_owned(),
        created: false,
    }))
}

/// Exact durable signed bootstrap identity, shared by writer replay and
/// read-only installation handoff. Role/bundle equality is insufficient.
fn matches_imported_preparation(
    release: &ModuleStaticDistributionRelease,
    build: &ModuleStaticDistributionBuild,
    payload: &ModuleStaticDistributionBootstrapReceiptPayload,
    receipt_digest: &str,
    actor_id: Uuid,
) -> bool {
    let preparation = &payload.preparation;
    release.distribution_release_id == payload.distribution_release_id
        && release.distribution_build_id == payload.preparation_id
        && release.predecessor_release_id.is_none()
        && release.release_revision == 1
        && release.admitted_by == actor_id
        && release.admission == preparation.admission
        && release.evidence == preparation.evidence
        && release.composition_revision == preparation.composition_revision
        && release.composition_digest == preparation.composition_digest
        && build.distribution_build_id == payload.preparation_id
        && build.predecessor_build_id.is_none()
        && build.preparation_source
            == crate::ModuleStaticDistributionPreparationSource::SignedBootstrap
        && build.status == ModuleStaticDistributionBuildStatus::Succeeded
        && build.bootstrap_receipt_digest.as_deref() == Some(receipt_digest)
        && build.completion_digest.as_deref() == Some(receipt_digest)
        && build.requested_by == actor_id
        && build.composition_revision == preparation.composition_revision
        && build.composition_digest == preparation.composition_digest
        && build.platform_source_reference == preparation.platform_source_reference
        && build.platform_source_digest == preparation.platform_source_digest
        && build.toolchain_digest == preparation.toolchain_digest
        && build.build_target == preparation.build_target
        && build.items == preparation.items
        && build.result.as_ref() == Some(&preparation.evidence)
}

fn revision_value(value: u64) -> Result<sea_orm::Value, ModuleStaticDistributionReleaseError> {
    i64::try_from(value)
        .map(Into::into)
        .map_err(|_| ModuleStaticDistributionReleaseError::RevisionOverflow)
}

fn distribution_error(
    error: crate::ModuleStaticDistributionError,
) -> ModuleStaticDistributionReleaseError {
    ModuleStaticDistributionReleaseError::Store(error.to_string())
}

fn store_error(error: impl std::fmt::Display) -> ModuleStaticDistributionReleaseError {
    ModuleStaticDistributionReleaseError::Store(error.to_string())
}

fn decode_fixed<const N: usize>(value: &str) -> Result<[u8; N], ()> {
    let decoded: [u8; N] = STANDARD
        .decode(value)
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())?;
    if STANDARD.encode(decoded) != value {
        return Err(());
    }
    Ok(decoded)
}

fn valid_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Duration;
    use ed25519_dalek::{Signer, SigningKey};
    use sea_orm::{Database, DbBackend, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    pub(crate) fn digest(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    pub(crate) fn context() -> ModuleCommandContext {
        ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "test:bootstrap".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        }
    }

    pub(crate) fn evidence() -> ModuleStaticDistributionBuildEvidence {
        let roles = vec![crate::ModuleStaticDistributionRoleArtifact {
            role: crate::ModuleStaticDistributionRole::Monolith,
            artifact_digest: digest('a'),
        }];
        ModuleStaticDistributionBuildEvidence {
            bundle_reference: "oci://distribution/bundle".into(),
            bundle_root_digest: digest('b'),
            role_set_digest: ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                .unwrap(),
            roles,
            sbom_reference: "oci://distribution/sbom".into(),
            sbom_digest: digest('c'),
            provenance_reference: "oci://distribution/provenance".into(),
            provenance_digest: digest('d'),
            signature_reference: "oci://distribution/signature".into(),
            signature_digest: digest('e'),
            test_evidence_reference: "oci://distribution/tests".into(),
            test_evidence_digest: digest('f'),
        }
    }

    pub(crate) fn admission() -> ModuleStaticDistributionReleaseAdmission {
        ModuleStaticDistributionReleaseAdmission {
            verifier_identity: "test-verifier".into(),
            policy_revision: "policy-current".into(),
            evidence_reference: "oci://distribution/admission".into(),
            evidence_digest: digest('a'),
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            test_evidence_verified: true,
            dependency_policy_verified: true,
        }
    }

    pub(crate) async fn setup_owner_schema(db: &DatabaseConnection) {
        db.execute_unprepared("CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY); CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY)").await.unwrap();
        db.execute_unprepared("CREATE TABLE module_static_tenant_lifecycle (active_idempotency_key TEXT, claim_owner TEXT NOT NULL)")
            .await.unwrap();
        let manager = SchemaManager::new(db);
        for migration in crate::migrations::migrations() {
            if ["000034", "000035"]
                .contains(&migration.name().split('_').nth(1).unwrap_or_default())
            {
                migration.up(&manager).await.unwrap();
            }
        }
        rustok_outbox::SysEventsMigration
            .up(&manager)
            .await
            .unwrap();
    }

    pub(crate) fn signed_receipt(
        issued_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> (ModuleStaticDistributionBootstrapReceipt, String) {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = key.verifying_key().to_bytes();
        let platform_source_digest = digest('a');
        let platform_source_reference = format!("cas://{platform_source_digest}");
        let toolchain_digest = digest('b');
        let build_target = "x86_64-unknown-linux-gnu".to_string();
        let items = Vec::new();
        let composition_digest = module_static_distribution_composition_digest(
            &platform_source_reference,
            &platform_source_digest,
            &toolchain_digest,
            &build_target,
            &items,
        )
        .unwrap();
        let preparation = ModuleStaticDistributionBootstrapPreparation {
            composition_revision: 1,
            composition_digest,
            platform_source_reference,
            platform_source_digest,
            toolchain_digest,
            build_target,
            items,
            evidence: evidence(),
            admission: admission(),
        };
        let payload = ModuleStaticDistributionBootstrapReceiptPayload {
            contract: MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT.into(),
            preparation_id: Uuid::new_v4(),
            distribution_release_id: Uuid::new_v4(),
            host_composition_revision: "1".into(),
            host_composition_hash: "a".repeat(64),
            preparation,
            migration_plan_digest: digest('b'),
            data_contract_digest: digest('c'),
            signer_key_digest: sha256_digest(&public),
            issued_at,
            expires_at,
        };
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
        let signature = STANDARD.encode(key.sign(&bytes).to_bytes());
        (
            ModuleStaticDistributionBootstrapReceipt { payload, signature },
            STANDARD.encode(public),
        )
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

    fn service(
        db: DatabaseConnection,
        key: String,
    ) -> SeaOrmModuleStaticDistributionBootstrapService {
        SeaOrmModuleStaticDistributionBootstrapService::with_infrastructure(
            db,
            ControlPlaneInfrastructure::new(
                std::sync::Arc::new(SkewedClock),
                std::sync::Arc::new(RandomIds),
            ),
            key,
        )
    }

    #[tokio::test]
    async fn sqlite_bootstrap_uses_database_clock_and_replays_only_exact_signed_material() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup_owner_schema(&db).await;
        let now = Utc::now();
        let (receipt, key) = signed_receipt(now - Duration::minutes(1), now + Duration::minutes(5));
        // A noncanonical spelling of the signature must not produce a
        // second receipt digest for the same signed bytes.
        let mut noncanonical = receipt.clone();
        noncanonical.signature.push(' ');
        assert!(noncanonical.verify(&key, now).is_err());
        let service = service(db.clone(), key);
        let command = ModuleStaticDistributionBootstrapImportCommand {
            receipt,
            context: context(),
        };
        let first = service.import(command.clone()).await.unwrap();
        assert!(first.created);
        assert_eq!(
            service.import(command.clone()).await.unwrap(),
            ModuleStaticDistributionBootstrapImportReceipt {
                created: false,
                ..first
            }
        );
        // The same ids, state revision and idempotency key are insufficient
        // if the stored verification evidence no longer matches the receipt.
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_static_distribution_release_admissions SET evidence_digest=?1",
            vec![digest('f').into()],
        ))
        .await
        .unwrap();
        assert!(matches!(
            service.import(command).await,
            Err(ModuleStaticDistributionReleaseError::IdempotencyConflict)
        ));
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_bootstrap_expiry_after_state_lock_and_concurrent_exact_replay() {
        use sea_orm::ConnectOptions;
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        async fn connection(url: &str) -> DatabaseConnection {
            let mut options = ConnectOptions::new(url);
            options
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            Database::connect(options).await.unwrap()
        }
        let admin = connection(&url).await;
        let a = connection(&url).await;
        let b = connection(&url).await;
        let monitor = connection(&url).await;
        let schema = format!("bootstrap_deadline_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!(
                "CREATE SCHEMA {schema}; SET search_path TO {schema}"
            ))
            .await
            .unwrap();
        for replica in [&a, &b] {
            replica
                .execute_unprepared(&format!("SET search_path TO {schema}"))
                .await
                .unwrap();
        }
        setup_owner_schema(&admin).await;
        let pid: i32 = a
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let pid_b: i32 = b
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let lock = admin.begin().await.unwrap();
        load_distribution_state(&lock, true).await.unwrap();
        let db_now: DateTime<Utc> = lock
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT clock_timestamp() AS now".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "now")
            .unwrap();
        let (receipt, key) =
            signed_receipt(db_now - Duration::minutes(1), db_now + Duration::seconds(2));
        let first = service(a.clone(), key);
        let task = tokio::spawn(async move {
            first
                .import(ModuleStaticDistributionBootstrapImportCommand {
                    receipt,
                    context: context(),
                })
                .await
        });
        let mut blocked = false;
        for _ in 0..100 {
            let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked", vec![pid.into()])).await.unwrap().unwrap();
            if row.try_get::<bool>("", "blocked").unwrap() {
                blocked = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(blocked, "import did not wait for the head lock");
        tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
        lock.commit().await.unwrap();
        assert!(matches!(
            task.await.unwrap(),
            Err(ModuleStaticDistributionReleaseError::VerificationDenied)
        ));
        assert_eq!(
            load_distribution_state(&admin, false)
                .await
                .unwrap()
                .revision,
            0
        );
        assert_eq!(load_release_state(&admin, false).await.unwrap().revision, 0);
        let row = admin
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT count(*) AS count FROM module_static_distribution_release_idempotency_keys"
                    .to_string(),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 0);

        let now = Utc::now();
        let (receipt, key) = signed_receipt(now - Duration::minutes(1), now + Duration::minutes(5));
        let cmd = ModuleStaticDistributionBootstrapImportCommand {
            receipt,
            context: context(),
        };
        let left = service(a, key.clone());
        let right = service(b, key);
        let lock = admin.begin().await.unwrap();
        load_distribution_state(&lock, true).await.unwrap();
        let first_cmd = cmd.clone();
        let one = tokio::spawn(async move { left.import(first_cmd).await });
        let two = tokio::spawn(async move { right.import(cmd).await });
        let mut both_blocked = false;
        for _ in 0..100 {
            let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT count(*)=2 AS blocked FROM pg_stat_activity WHERE pid IN ($1,$2) AND wait_event_type='Lock'",
                vec![pid.into(),pid_b.into()])).await.unwrap().unwrap();
            if row.try_get::<bool>("", "blocked").unwrap() {
                both_blocked = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(both_blocked, "imports did not contend on the owner locks");
        lock.commit().await.unwrap();
        let one = one.await.unwrap().unwrap();
        let two = two.await.unwrap().unwrap();
        assert_ne!(one.created, two.created);
        assert_eq!(one.distribution_release_id, two.distribution_release_id);
        assert_eq!(one.receipt_digest, two.receipt_digest);
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[test]
    fn bootstrap_import_digest_ignores_observability_context() {
        let context = ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "test:static-distribution-bootstrap".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        };
        let receipt_digest = format!("sha256:{}", "a".repeat(64));
        let public_key = STANDARD.encode([7_u8; 32]);
        let initial = bootstrap_import_request_digest(&receipt_digest, &public_key, &context)
            .expect("bootstrap request digest");
        let mut changed_context = context.clone();
        changed_context.trace_id = "test:static-distribution-bootstrap:other".to_string();
        changed_context.correlation_id = Uuid::new_v4();
        let changed_observability =
            bootstrap_import_request_digest(&receipt_digest, &public_key, &changed_context)
                .expect("changed bootstrap request digest");
        assert_eq!(initial, changed_observability);

        changed_context.actor_id = Uuid::new_v4();
        let changed_actor =
            bootstrap_import_request_digest(&receipt_digest, &public_key, &changed_context)
                .expect("changed-actor bootstrap request digest");
        assert_ne!(initial, changed_actor);
    }
}
