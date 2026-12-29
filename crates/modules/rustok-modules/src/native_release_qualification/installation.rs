//! Deployment-owned preparation of an exact admitted native release.
//! Worker grants do not authorize installation; the operator provisions a
//! separate, expiring target-bound grant. No serving or rollout mutation.
use super::*;
use crate::native_candidate_lease::{database_time_ms, recorded_lease};
use crate::{
    ModuleControlPlane, ModuleStaticDistributionBootstrapReceipt,
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionInstallBinding,
    NativeServerFile, NativeServerPublicationVerifier, OciArtifactReference,
    verify_native_server_inventory,
};
use futures_util::{StreamExt, stream::BoxStream};
use rustok_runtime::{
    InstanceLayout, NativeArtifactStage, RoleMaterializationReceipt, RoleMaterializationRequest,
    inspect_instance_layout, materialize_role, verified_native_cache_entry,
    verify_materialized_role,
};
use std::{path::Path, time::Duration};

const MAX_GRANT_BYTES: usize = 32 * 1024;
const MAX_RECEIPT_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseInstallRequest {
    pub context: ModuleCommandContext,
    pub build_id: Uuid,
    pub admission_id: Uuid,
    pub target_id: Uuid,
    pub expected_payload_digest: String,
}

impl NativeReleaseInstallRequest {
    pub fn validate(&self) -> Result<(), NativeServerPublicationError> {
        if self.context.validate().is_err()
            || self.context.tenant_id.is_some()
            || self.build_id.is_nil()
            || self.admission_id.is_nil()
            || self.target_id.is_nil()
            || self.context.idempotency_key == self.admission_id
            || !is_sha256_digest(&self.expected_payload_digest)
        {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        Ok(())
    }
}

/// Exact independent installation review. The operator must obtain the
/// release authority from its own trusted review, not from worker JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseInstallGrant {
    pub request: NativeReleaseInstallRequest,
    pub authority: NativeReleaseQualificationAuthority,
    pub expires_at_ms: i64,
}

impl NativeReleaseInstallGrant {
    fn validate(&self) -> Result<(), NativeServerPublicationError> {
        self.request.validate()?;
        validate_authority(&self.authority)?;
        if self.expires_at_ms <= 0 {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        Ok(())
    }
}

/// The DB-owning trusted operator, never a native build worker. Exact replay
/// of an approval cannot undo the irreversible withdrawal of that grant.
pub struct NativeReleaseInstallRegistry {
    db: DatabaseConnection,
}

impl NativeReleaseInstallRegistry {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn approve(
        &self,
        grant: NativeReleaseInstallGrant,
    ) -> Result<bool, NativeServerPublicationError> {
        grant.validate()?;
        let tx = transaction(&self.db).await?;
        if let Some((previous, enabled)) =
            read_grant(&tx, grant.request.context.idempotency_key).await?
        {
            if previous != grant {
                return Err(NativeServerPublicationError::ReleaseConflict);
            }
            tx.commit().await?;
            return Ok(enabled);
        }
        ensure_unexpired(&tx, &grant).await?;
        read_input(&tx, &grant).await?;
        let backend =
            SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        let args = (1..=6)
            .map(|n| backend.placeholder(n))
            .collect::<Vec<_>>()
            .join(", ");
        let json = serde_json::to_string(&grant)
            .map_err(|_| NativeServerPublicationError::InvalidCommand)?;
        if json.len() > MAX_GRANT_BYTES {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_native_release_install_grants (installation_id,build_id,admission_id,target_id,expires_at_ms,grant_json,enabled) VALUES ({args},1) ON CONFLICT DO NOTHING"),
            [grant.request.context.idempotency_key.to_string().into(), grant.request.build_id.to_string().into(), grant.request.admission_id.to_string().into(), grant.request.target_id.to_string().into(), grant.expires_at_ms.into(), json.into()])).await?;
        let (previous, enabled) = read_grant(&tx, grant.request.context.idempotency_key)
            .await?
            .ok_or(NativeServerPublicationError::ReleaseConflict)?;
        if previous != grant {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        ensure_unexpired(&tx, &grant).await?;
        tx.commit().await?;
        Ok(enabled)
    }

    pub async fn revoke(
        &self,
        expected: NativeReleaseInstallGrant,
    ) -> Result<(), NativeServerPublicationError> {
        expected.validate()?;
        let tx = transaction(&self.db).await?;
        let (current, enabled) = read_grant(&tx, expected.request.context.idempotency_key)
            .await?
            .ok_or(NativeServerPublicationError::Unauthorized)?;
        if current != expected {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        if enabled {
            let backend =
                SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
            tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
                format!("UPDATE module_native_release_install_grants SET enabled=0 WHERE installation_id={}", backend.placeholder(1)),
                [expected.request.context.idempotency_key.to_string().into()])).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Materialization coordinates for the existing installer/rollout adapter.
/// A serialized binding is descriptive only. It cannot grant an install.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseInstallBinding {
    pub request: NativeReleaseInstallRequest,
    pub admission: NativeReleaseAdmissionReceipt,
}

/// Descriptive result of the complete local target preparation. It combines
/// existing owner binding, runtime journals and process-only observation;
/// it is neither an install credential nor a rollout/health receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NativeReleasePreparedTarget {
    pub binding: NativeReleaseInstallBinding,
    pub roles: Vec<RoleMaterializationReceipt>,
    /// Existing distribution evidence coordinates for independent bootstrap review.
    pub distribution_evidence: ModuleStaticDistributionBuildEvidence,
    pub startup_probe: rustok_runtime::NativeStartupProbeResponse,
}

/// Sealed read-only preflight result. Only the independent owner can create
/// it after re-verifying all four signed subjects and executable layer bytes.
pub struct NativeReleaseInstallSelection {
    binding: NativeReleaseInstallBinding,
    grant: NativeReleaseInstallGrant,
    expected_startup: rustok_runtime::NativeStartupProbeResponse,
}

impl NativeReleaseInstallSelection {
    pub fn binding(&self) -> &NativeReleaseInstallBinding {
        &self.binding
    }
}

/// Exact immutable OCI layer reader. Its output is never trusted without
/// independently checking the signed inventory's length and digest.
#[async_trait]
pub trait NativeReleaseExecutableReader: Send + Sync {
    async fn read_executable(
        &self,
        artifact: &OciArtifactReference,
        file: &NativeServerFile,
    ) -> Result<
        BoxStream<'static, Result<bytes::Bytes, NativeServerPublicationError>>,
        NativeServerPublicationError,
    >;
}

#[async_trait]
impl<V: NativeReleaseExecutableReader + ?Sized> NativeReleaseExecutableReader
    for std::sync::Arc<V>
{
    async fn read_executable(
        &self,
        artifact: &OciArtifactReference,
        file: &NativeServerFile,
    ) -> Result<
        BoxStream<'static, Result<bytes::Bytes, NativeServerPublicationError>>,
        NativeServerPublicationError,
    > {
        (**self).read_executable(artifact, file).await
    }
}

pub struct NativeReleaseInstallService<V> {
    db: DatabaseConnection,
    verifier: V,
    source_cas: CasArchiveStore,
}

struct InstallInput {
    admission: NativeReleaseAdmissionReceipt,
    source: NativeCandidateSource,
}

impl<
    V: NativeServerPublicationVerifier + NativeReleaseEvidenceVerifier + NativeReleaseBundleVerifier,
> NativeReleaseInstallService<V>
{
    pub(crate) fn new(db: DatabaseConnection, verifier: V, source_cas: CasArchiveStore) -> Self {
        Self {
            db,
            verifier,
            source_cas,
        }
    }

    /// No active build lease is needed after admission. Historical lease
    /// identity and current serving base must match the admitted source.
    pub async fn prepare(
        &self,
        request: NativeReleaseInstallRequest,
    ) -> Result<NativeReleaseInstallSelection, NativeServerPublicationError> {
        request.validate()?;
        let started = tokio::time::Instant::now();
        let tx = transaction(&self.db).await?;
        let grant = require_grant(&tx, &request).await?;
        let input = read_input(&tx, &grant).await?;
        let deadline = commit_live_deadline(tx, &grant, started).await?;
        // The owner snapshot is only descriptive until all signed subjects
        // have been verified. Fence that read-only external work as well as
        // later installation steps; no transaction remains open during I/O.
        let verification = async {
            verify_source_overlay(&self.source_cas, &input.source).await?;
            self.verify_exact(&input, &grant).await
        };
        let expected_startup = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => return Err(NativeServerPublicationError::Unauthorized),
            error = self.wait_for_withdrawal(&grant, &input.admission) => return Err(error),
            result = verification => result?,
        };
        let selection = NativeReleaseInstallSelection {
            binding: NativeReleaseInstallBinding {
                request,
                admission: input.admission,
            },
            grant,
            expected_startup,
        };
        self.check_current(&selection).await?;
        Ok(selection)
    }

    /// Call before each external installer/materializer action. It only
    /// checks the already sealed selection, current independent grant and
    /// unchanged owner admission/source; it cannot prepare a different one.
    pub async fn check_current(
        &self,
        selection: &NativeReleaseInstallSelection,
    ) -> Result<(), NativeServerPublicationError> {
        self.current_deadline(&selection.grant, &selection.binding.admission)
            .await
            .map(|_| ())
    }

    /// Bound local execution with the authoritative DB clock. Using the
    /// monotonic sample before the transaction can only shorten the budget,
    /// including lock waits and commit latency.
    async fn current_deadline(
        &self,
        grant: &NativeReleaseInstallGrant,
        admission: &NativeReleaseAdmissionReceipt,
    ) -> Result<tokio::time::Instant, NativeServerPublicationError> {
        let started = tokio::time::Instant::now();
        let tx = transaction(&self.db).await?;
        let current = require_grant(&tx, &grant.request).await?;
        let input = read_input(&tx, &current).await?;
        if current != *grant || input.admission != *admission {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        commit_live_deadline(tx, &current, started).await
    }

    /// A stalled registry or child must not hide withdrawal or let a slow
    /// owner read extend the independently approved execution window.
    async fn wait_for_withdrawal(
        &self,
        grant: &NativeReleaseInstallGrant,
        admission: &NativeReleaseAdmissionReceipt,
    ) -> NativeServerPublicationError {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            match tokio::time::timeout(
                Duration::from_millis(800),
                self.current_deadline(grant, admission),
            )
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => return error,
                Err(_) => return NativeServerPublicationError::Unauthorized,
            }
        }
    }

    /// Complete the local preparation in one trusted owner operation. Reuse
    /// the already verified selection and the sole runtime cache/materializer
    /// and offline probe, rather than re-authorizing each stage or inventing a
    /// second lifecycle. Return evidence only after all stages succeed.
    ///
    /// A failed or interrupted call may retain inert immutable cache/role
    /// files and operation journals; exact replay converges through the same
    /// existing stages. No migration, seed, serving or rollout is authorized.
    #[cfg(any(target_os = "linux", windows))]
    pub async fn prepare_local_target(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
    ) -> Result<NativeReleasePreparedTarget, NativeServerPublicationError>
    where
        V: NativeReleaseExecutableReader,
    {
        let distribution_evidence = distribution_evidence(selection)?;
        self.stage_executables(selection, instance_root).await?;
        let roles = self
            .materialize_selected_roles(selection, instance_root)
            .await?;
        // The probe independently revalidates the entire cached inventory,
        // every materialized role and operation journal before and after the
        // child, and rechecks the current grant after confirmed settlement.
        let startup_probe = Box::pin(self.probe_prepared_roles(selection, instance_root)).await?;
        Ok(NativeReleasePreparedTarget {
            binding: selection.binding.clone(),
            roles,
            distribution_evidence,
            startup_probe,
        })
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    pub async fn prepare_local_target(
        &self,
        _selection: &NativeReleaseInstallSelection,
        _instance_root: &Path,
    ) -> Result<NativeReleasePreparedTarget, NativeServerPublicationError>
    where
        V: NativeReleaseExecutableReader,
    {
        // Refuse before any local mutation where process observation is not
        // supported, rather than return partially prepared success.
        Err(NativeServerPublicationError::VerificationUnavailable)
    }

    /// Verify that an independently signed existing first-install bootstrap
    /// receipt describes the exact admitted native bundle and prepared target.
    /// The receipt remains input to the existing installer/ledger; this check
    /// never imports it, admits a distribution, or authorizes migration/seed.
    /// The supervisor public key must be provisioned outside candidate input.
    pub async fn verify_bootstrap_handoff(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
        receipt: &ModuleStaticDistributionBootstrapReceipt,
        trusted_public_key: &str,
    ) -> Result<String, NativeServerPublicationError> {
        // Validate the independent signature, time and actual native evidence
        // before any target process starts. Revalidate after child settlement.
        self.check_bootstrap_receipt(selection, receipt, trusted_public_key)
            .await?;
        Box::pin(self.probe_prepared_roles(selection, instance_root)).await?;
        self.check_bootstrap_receipt(selection, receipt, trusted_public_key)
            .await?;
        receipt
            .digest()
            .map_err(|_| NativeServerPublicationError::VerificationRejected)
    }

    /// Read the existing target owner's imported bootstrap and verify the
    /// native preparation against that exact current record. The target DB
    /// connection is independently selected by deployment, not the worker.
    /// The returned existing binding is descriptive; no rollout or database
    /// migration is authorized by this cross-owner observation.
    pub async fn verify_imported_bootstrap_handoff(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
        receipt: &ModuleStaticDistributionBootstrapReceipt,
        trusted_public_key: &str,
        target_db: &DatabaseConnection,
    ) -> Result<ModuleStaticDistributionInstallBinding, NativeServerPublicationError> {
        self.check_bootstrap_receipt(selection, receipt, trusted_public_key)
            .await?;
        let target = ModuleControlPlane::new(target_db.clone())
            .static_distribution_bootstrap(trusted_public_key.to_owned());
        let resolve = || async {
            tokio::time::timeout(
                Duration::from_secs(5),
                target
                    .resolve_imported_install_binding(receipt, selection.binding.request.target_id),
            )
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
            .map_err(|error| match error {
                crate::ModuleStaticDistributionReleaseError::Store(_) => {
                    NativeServerPublicationError::VerificationUnavailable
                }
                _ => NativeServerPublicationError::VerificationRejected,
            })
        };
        // A merely signed but unimported receipt must not enter the probe.
        let binding = resolve().await?;
        Box::pin(self.probe_prepared_roles(selection, instance_root)).await?;
        if resolve().await? != binding {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        self.check_bootstrap_receipt(selection, receipt, trusted_public_key)
            .await?;
        Ok(binding)
    }

    async fn check_bootstrap_receipt(
        &self,
        selection: &NativeReleaseInstallSelection,
        receipt: &ModuleStaticDistributionBootstrapReceipt,
        trusted_public_key: &str,
    ) -> Result<(), NativeServerPublicationError> {
        let started = tokio::time::Instant::now();
        let tx = transaction(&self.db).await?;
        let grant = require_grant(&tx, &selection.binding.request).await?;
        let current = read_input(&tx, &grant).await?;
        if grant != selection.grant || current.admission != selection.binding.admission {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let backend =
            SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        let now = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
            database_time_ms(&tx, backend).await?,
        )
        .ok_or(NativeServerPublicationError::VerificationUnavailable)?;
        receipt
            .verify(trusted_public_key, now)
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let payload = &receipt.payload;
        let preparation = &payload.preparation;
        let identity = &selection
            .binding
            .admission
            .bundle_payload
            .publication
            .inventory
            .identity;
        if preparation.evidence != distribution_evidence(selection)?
            || preparation.platform_source_digest != identity.binding.platform_source_digest
            || preparation.toolchain_digest != identity.toolchain_digest
            || preparation.build_target != identity.target
            || payload.host_composition_revision != selection.expected_startup.composition_revision
            || payload.host_composition_hash != selection.expected_startup.composition_hash
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        // Recheck receipt time on the same DB clock after signature/content
        // validation, then fence the current grant and transaction commit.
        let now = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
            database_time_ms(&tx, backend).await?,
        )
        .ok_or(NativeServerPublicationError::VerificationUnavailable)?;
        let remaining = payload
            .expires_at
            .timestamp_millis()
            .checked_sub(now.timestamp_millis())
            .and_then(|value| u64::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or(NativeServerPublicationError::VerificationRejected)?;
        let receipt_deadline = started
            .checked_add(Duration::from_millis(remaining))
            .ok_or(NativeServerPublicationError::VerificationRejected)?;
        commit_live_deadline(tx, &grant, started).await?;
        if tokio::time::Instant::now() >= receipt_deadline {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(())
    }

    /// Stage every signed executable (including an optional Iggy companion)
    /// into the existing deployment cache of the exact prepared target. A
    /// serialized binding cannot enter this method in place of the selection.
    /// This writes only inert digest-addressed bytes, not a rollout or a role.
    pub async fn stage_executables(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
    ) -> Result<(), NativeServerPublicationError>
    where
        V: NativeReleaseExecutableReader,
    {
        self.check_current(selection).await?;
        let layout = install_layout(selection, instance_root)?;
        let server = &selection.binding.admission.bundle_payload.publication;
        let mut verified = Vec::new();
        // Every layer must be complete before any newly downloaded bytes are
        // published. Reuse only verified cache entries, never partial files.
        for file in &server.inventory.files {
            self.check_current(selection).await?;
            if verified_native_cache_entry(&layout, &file.digest, file.bytes)
                .map_err(|_| NativeServerPublicationError::Materialization)?
            {
                continue;
            }
            let deadline = self
                .current_deadline(&selection.grant, &selection.binding.admission)
                .await?;
            let transfer = tokio::time::timeout(Duration::from_secs(300), async {
                let mut stage = NativeArtifactStage::begin(&layout, &file.digest, file.bytes)
                    .map_err(|_| NativeServerPublicationError::Materialization)?;
                let mut stream = self
                    .verifier
                    .read_executable(&server.command.artifact, file)
                    .await?;
                while let Some(chunk) = stream.next().await {
                    stage
                        .append(&chunk?)
                        .await
                        .map_err(|_| NativeServerPublicationError::Materialization)?;
                }
                stage
                    .finish()
                    .await
                    .map_err(|_| NativeServerPublicationError::Materialization)
            });
            // Dropping a cancelled transfer drops its private staging guard.
            // Even a registry that never supplies another byte cannot keep
            // downloading under a withdrawn or expired grant.
            let stage = tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => return Err(NativeServerPublicationError::Unauthorized),
                error = self.wait_for_withdrawal(&selection.grant, &selection.binding.admission) => return Err(error),
                result = transfer => result.map_err(|_| NativeServerPublicationError::VerificationUnavailable)??,
            };
            verified.push(stage);
        }
        for stage in verified {
            self.check_current(selection).await?;
            stage
                .publish()
                .map_err(|_| NativeServerPublicationError::Materialization)?;
        }
        self.check_current(selection).await?;
        // Check every exact cache entry again, including replayed entries.
        check_install_cache(&layout, &server.inventory.files)?;
        self.check_current(selection).await
    }

    /// Prepare the exact independently selected role set using the existing
    /// runtime materializer. All signed companion bytes must already be staged.
    /// Native bundle payload digest, not an OCI image digest, names the local
    /// immutable release directory. Neither this command nor its receipts
    /// create a distribution release, rollout, health report, or serving right.
    pub async fn materialize_selected_roles(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
    ) -> Result<Vec<RoleMaterializationReceipt>, NativeServerPublicationError> {
        self.check_current(selection).await?;
        let layout = install_layout(selection, instance_root)?;
        let admission = &selection.binding.admission;
        let payload = &admission.bundle_payload;
        let requests = selected_role_requests(selection)?;
        check_install_cache(&layout, &payload.publication.inventory.files)?;
        let mut receipts = Vec::with_capacity(requests.len());
        for request in &requests {
            self.check_current(selection).await?;
            let current = install_layout(selection, instance_root)?;
            if current != layout {
                return Err(NativeServerPublicationError::Unauthorized);
            }
            // The copy is blocking and immutable. Never hold an owner lock
            // while it runs; a withdrawn grant cannot receive a success result.
            let request = request.clone();
            let role_layout = layout.clone();
            let receipt =
                tokio::task::spawn_blocking(move || materialize_role(&role_layout, request))
                    .await
                    .map_err(|_| NativeServerPublicationError::Materialization)?
                    .map_err(|_| NativeServerPublicationError::Materialization)?;
            self.check_current(selection).await?;
            receipts.push(receipt);
        }
        // Do not publish an aggregate success without rereading each existing
        // role and exact operation journal. Inert partial copies may be reused by
        // an authorized replay, but they do not constitute a completed return.
        let current = install_layout(selection, instance_root)?;
        if current != layout {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        for request in &requests {
            let request = request.clone();
            let role_layout = layout.clone();
            tokio::task::spawn_blocking(move || verify_materialized_role(&role_layout, &request))
                .await
                .map_err(|_| NativeServerPublicationError::Materialization)?
                .map_err(|_| NativeServerPublicationError::Materialization)?;
        }
        check_install_cache(&layout, &payload.publication.inventory.files)?;
        self.check_current(selection).await?;
        Ok(receipts)
    }

    /// Explicit offline process-only check of the exact prepared server. All
    /// selected roles share the identical signed binary; verify every role
    /// journal, then execute one private snapshot with a fresh challenge.
    /// The signed test evidence fixes its expected composition identity.
    /// No application bootstrap, rollout, health or serving is authorized.
    #[cfg(any(target_os = "linux", windows))]
    pub async fn probe_prepared_roles(
        &self,
        selection: &NativeReleaseInstallSelection,
        instance_root: &Path,
    ) -> Result<rustok_runtime::NativeStartupProbeResponse, NativeServerPublicationError> {
        use rustok_runtime::{NativeStartupProbe, snapshot_native_role_for_probe};
        self.check_current(selection).await?;
        let layout = install_layout(selection, instance_root)?;
        let requests = selected_role_requests(selection)?;
        let files = &selection
            .binding
            .admission
            .bundle_payload
            .publication
            .inventory
            .files;
        check_install_cache(&layout, files)?;
        for request in &requests {
            self.check_current(selection).await?;
            let request = request.clone();
            let layout = layout.clone();
            tokio::task::spawn_blocking(move || verify_materialized_role(&layout, &request))
                .await
                .map_err(|_| NativeServerPublicationError::Materialization)?
                .map_err(|_| NativeServerPublicationError::Materialization)?;
        }
        let probe_layout = layout.clone();
        let request = requests[0].clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            snapshot_native_role_for_probe(&probe_layout, &request)
        })
        .await
        .map_err(|_| NativeServerPublicationError::Materialization)?
        .map_err(|_| NativeServerPublicationError::Materialization)?;
        if install_layout(selection, instance_root)? != layout {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let deadline = self
            .current_deadline(&selection.grant, &selection.binding.admission)
            .await?;
        let mut probe = NativeStartupProbe::start(snapshot)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        // The child stays owned outside both futures. If grant renewal/read
        // stalls, expiry or withdrawal still fails closed and settles it.
        let result = {
            let observe = probe.observe();
            let watch = self.wait_for_withdrawal(&selection.grant, &selection.binding.admission);
            tokio::pin!(observe, watch);
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => Err(NativeServerPublicationError::Unauthorized),
                error = &mut watch => Err(error),
                response = &mut observe => response.map_err(|_| NativeServerPublicationError::VerificationRejected),
            }
        };
        probe
            .settle()
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        let response = result?;
        if response.composition_hash != selection.expected_startup.composition_hash
            || response.composition_revision != selection.expected_startup.composition_revision
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        if install_layout(selection, instance_root)? != layout {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        check_install_cache(&layout, files)?;
        for request in requests {
            let layout = layout.clone();
            tokio::task::spawn_blocking(move || verify_materialized_role(&layout, &request))
                .await
                .map_err(|_| NativeServerPublicationError::Materialization)?
                .map_err(|_| NativeServerPublicationError::Materialization)?;
        }
        self.check_current(selection).await?;
        Ok(response)
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    pub async fn probe_prepared_roles(
        &self,
        _selection: &NativeReleaseInstallSelection,
        _instance_root: &Path,
    ) -> Result<rustok_runtime::NativeStartupProbeResponse, NativeServerPublicationError> {
        Err(NativeServerPublicationError::VerificationUnavailable)
    }

    async fn verify_exact(
        &self,
        input: &InstallInput,
        grant: &NativeReleaseInstallGrant,
    ) -> Result<rustok_runtime::NativeStartupProbeResponse, NativeServerPublicationError> {
        let saved = &input.admission;
        let command = &saved.command.qualification;
        let server = &saved.bundle_payload.publication;
        let authority = &grant.authority;
        let verified = self
            .verifier
            .verify(&server.command, &authority.publication)
            .await?;
        if !verified.signature_verified
            || verified.artifact != server.command.artifact
            || verified.signature != server.command.signature
            || verified.policy_revision != authority.publication.policy_revision
            || verified.signer_identity != authority.publication.signer_identity
            || verified.verified_files != server.inventory.files
            || verify_native_server_inventory(
                &server.command.artifact,
                &verified.manifest_bytes,
                &verified.config_bytes,
            )
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?
                != server.inventory
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let plan = input.source.release_input().execution_plan();
        let documents = self
            .verifier
            .verify_evidence(
                server,
                &authority.publication,
                plan,
                &command.build_evidence,
                &command.test_evidence,
            )
            .await?;
        let (selected_roles, inputs) =
            qualify_documents(command, authority, server, plan, &documents)?;
        let evidence_digest = qualification_digest(
            command,
            authority,
            server,
            &selected_roles,
            &inputs,
            &documents,
        )?;
        let qualification = NativeReleaseQualification {
            command: command.clone(),
            authority: authority.clone(),
            publication: server.clone(),
            plan: plan.clone(),
            selected_roles,
            build_inputs_digest: inputs,
            evidence_digest,
        };
        let expected = qualification.bundle_payload();
        let bytes = self
            .verifier
            .verify_bundle(server, &authority.publication, &saved.command.bundle)
            .await?;
        if expected != saved.bundle_payload
            || bytes != expected.encode()?
            || sha256_digest(&bytes) != saved.payload_digest
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(NativeReleaseTestEvidence::verify_for(
            &documents.tests,
            server,
            &command.build_evidence,
            plan,
        )?
        .startup_probe)
    }
}

/// Project only independently reverified coordinates into the existing
/// distribution contract. Native build evidence contains both SBOM and
/// provenance in one signed referrer; both existing fields refer to those
/// same actual immutable bytes, not new synthetic standalone documents.
/// The distribution bundle root is the OCI manifest digest as in the static
/// publisher, not the native payload digest used for local preparation.
fn distribution_evidence(
    selection: &NativeReleaseInstallSelection,
) -> Result<ModuleStaticDistributionBuildEvidence, NativeServerPublicationError> {
    let admission = &selection.binding.admission;
    let payload = &admission.bundle_payload;
    let bundle = &admission.command.bundle;
    let evidence = ModuleStaticDistributionBuildEvidence {
        bundle_reference: bundle.artifact.canonical(),
        bundle_root_digest: bundle.artifact.digest.clone(),
        role_set_digest: payload.selected_roles.role_set_digest.clone(),
        roles: payload.selected_roles.roles.clone(),
        sbom_reference: payload.build_evidence.artifact.canonical(),
        sbom_digest: payload.build_evidence.artifact.digest.clone(),
        provenance_reference: payload.build_evidence.artifact.canonical(),
        provenance_digest: payload.build_evidence.artifact.digest.clone(),
        signature_reference: bundle.signature.canonical(),
        signature_digest: bundle.signature.digest.clone(),
        test_evidence_reference: payload.test_evidence.artifact.canonical(),
        test_evidence_digest: payload.test_evidence.artifact.digest.clone(),
    };
    evidence
        .validate()
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
    Ok(evidence)
}

fn selected_role_requests(
    selection: &NativeReleaseInstallSelection,
) -> Result<Vec<RoleMaterializationRequest>, NativeServerPublicationError> {
    let admission = &selection.binding.admission;
    let payload = &admission.bundle_payload;
    let operation_id = selection.binding.request.context.idempotency_key;
    let mut requests = Vec::with_capacity(payload.selected_roles.roles.len());
    // The sealed selection was rederived from the independently required
    // role set. Be explicit that every current role uses the fixed server,
    // not the companion executable or the manifest digest.
    let server = payload
        .publication
        .inventory
        .files
        .first()
        .ok_or(NativeServerPublicationError::VerificationRejected)?;
    for role in &payload.selected_roles.roles {
        if role.artifact_digest != server.digest {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        requests.push(RoleMaterializationRequest {
            operation_id,
            role: role.role.as_str().into(),
            bundle_digest: admission.payload_digest.clone(),
            artifact_digest: role.artifact_digest.clone(),
        });
    }
    if requests.is_empty() {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    Ok(requests)
}

/// Compute one conservative monotonic deadline from the authoritative DB
/// clock and the sample taken before owner lock acquisition. A commit that
/// finishes after the deadline can never authorize external work.
async fn commit_live_deadline(
    tx: DatabaseTransaction,
    grant: &NativeReleaseInstallGrant,
    started: tokio::time::Instant,
) -> Result<tokio::time::Instant, NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let now = database_time_ms(&tx, backend).await?;
    let remaining = grant
        .expires_at_ms
        .checked_sub(now)
        .and_then(|value| u64::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or(NativeServerPublicationError::Unauthorized)?;
    let deadline = started
        .checked_add(Duration::from_millis(remaining))
        .ok_or(NativeServerPublicationError::Unauthorized)?;
    tx.commit().await?;
    if tokio::time::Instant::now() >= deadline {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    Ok(deadline)
}

async fn transaction(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, NativeServerPublicationError> {
    let tx = begin_fenced_transaction(db).await?;
    set_platform_scope(&tx).await?;
    Ok(tx)
}

async fn ensure_unexpired(
    tx: &DatabaseTransaction,
    grant: &NativeReleaseInstallGrant,
) -> Result<(), NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    if database_time_ms(tx, backend).await? >= grant.expires_at_ms {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    Ok(())
}

fn install_layout(
    selection: &NativeReleaseInstallSelection,
    instance_root: &Path,
) -> Result<InstanceLayout, NativeServerPublicationError> {
    let root = instance_root
        .to_str()
        .filter(|_| instance_root.is_absolute())
        .ok_or(NativeServerPublicationError::InvalidCommand)?;
    let layout = inspect_instance_layout(root, instance_root)
        .map_err(|_| NativeServerPublicationError::Materialization)?;
    if layout.placement().instance_id != selection.binding.request.target_id {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    Ok(layout)
}

fn check_install_cache(
    layout: &InstanceLayout,
    files: &[NativeServerFile],
) -> Result<(), NativeServerPublicationError> {
    for file in files {
        if !verified_native_cache_entry(layout, &file.digest, file.bytes)
            .map_err(|_| NativeServerPublicationError::Materialization)?
        {
            return Err(NativeServerPublicationError::Materialization);
        }
    }
    Ok(())
}

async fn require_grant(
    tx: &DatabaseTransaction,
    request: &NativeReleaseInstallRequest,
) -> Result<NativeReleaseInstallGrant, NativeServerPublicationError> {
    let (grant, enabled) = read_grant(tx, request.context.idempotency_key)
        .await?
        .ok_or(NativeServerPublicationError::Unauthorized)?;
    if !enabled || grant.request != *request {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    ensure_unexpired(tx, &grant).await?;
    Ok(grant)
}

async fn read_grant(
    tx: &DatabaseTransaction,
    installation_id: Uuid,
) -> Result<Option<(NativeReleaseInstallGrant, bool)>, NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT build_id,admission_id,target_id,expires_at_ms,grant_json,enabled FROM module_native_release_install_grants WHERE installation_id={}{}", backend.placeholder(1), lock),
        [installation_id.to_string().into()])).await?;
    row.map(|row| {
        let json: String = row.try_get("", "grant_json")?;
        if json.len() > MAX_GRANT_BYTES {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        let grant: NativeReleaseInstallGrant = serde_json::from_str(&json)
            .map_err(|_| NativeServerPublicationError::ReleaseConflict)?;
        grant.validate()?;
        let enabled: i32 = row.try_get("", "enabled")?;
        if ![0, 1].contains(&enabled)
            || grant.request.context.idempotency_key != installation_id
            || grant.request.build_id.to_string() != row.try_get::<String>("", "build_id")?
            || grant.request.admission_id.to_string()
                != row.try_get::<String>("", "admission_id")?
            || grant.request.target_id.to_string() != row.try_get::<String>("", "target_id")?
            || grant.expires_at_ms != row.try_get::<i64>("", "expires_at_ms")?
        {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        Ok((grant, enabled == 1))
    })
    .transpose()
}

async fn read_input(
    tx: &DatabaseTransaction,
    grant: &NativeReleaseInstallGrant,
) -> Result<InstallInput, NativeServerPublicationError> {
    let request = &grant.request;
    let source = read_bound_source(tx, request.build_id, true).await?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT publication_id,receipt_json FROM module_native_release_admissions WHERE build_id={} AND admission_id={}", backend.placeholder(1), backend.placeholder(2)),
        [request.build_id.to_string().into(),request.admission_id.to_string().into()])).await?
        .ok_or(NativeServerPublicationError::ReleaseConflict)?;
    let json: String = row.try_get("", "receipt_json")?;
    if json.len() > MAX_RECEIPT_BYTES {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    let admission: NativeReleaseAdmissionReceipt = serde_json::from_str(&json)
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
    let qualified = &admission.command.qualification;
    let server = read_publication(tx, backend, qualified).await?;
    let reservation = publication::read_reservation(tx, request.build_id)
        .await?
        .ok_or(NativeServerPublicationError::ReleaseConflict)?;
    if qualified.build_id != request.build_id
        || qualified.context.idempotency_key != request.admission_id
        || qualified.publication_id.to_string() != row.try_get::<String>("", "publication_id")?
        || admission.payload_digest != request.expected_payload_digest
        || sha256_digest(&admission.bundle_payload.encode()?) != admission.payload_digest
        || reservation.command != *qualified
        || reservation.payload != admission.bundle_payload
        || reservation.digest != admission.payload_digest
        || reservation.authority != grant.authority
        || server != admission.bundle_payload.publication
        || server.authority != grant.authority.publication
    {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    admission.command.bundle.validate_for(&server, qualified)?;
    let lease = recorded_lease(tx, backend, server.command.lease_id)
        .await?
        .filter(|lease| {
            lease.build_id == request.build_id
                && lease.request_id == server.command.lease_request.request_id
                && lease.worker_id == server.authority.worker_id
        })
        .ok_or(NativeServerPublicationError::VerificationRejected)?;
    check_inventory(&server.authority, &source, &lease, &server.inventory)?;
    Ok(InstallInput { admission, source })
}
