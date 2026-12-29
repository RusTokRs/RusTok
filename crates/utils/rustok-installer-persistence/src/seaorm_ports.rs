use rustok_auth::{AuthUserBootstrapDbWriter, AuthUserBootstrapRecord, AuthUserBootstrapRequest};
use rustok_events_module::{
    EventDeliveryProfile, database_publisher, verify_installation_publisher_profile,
};
use rustok_installer::{
    DatabaseEngine, InstallAdminOutcome, InstallAdminPort, InstallApplyOptions,
    InstallBootstrapPort, InstallDatabasePort, InstallDatabaseReady, InstallDemoOutcome,
    InstallDemoPort, InstallDeploymentPort, InstallDistributionDeployment,
    InstallDistributionDeploymentRequest, InstallDistributionPreparation,
    InstallDistributionPreparationRequest, InstallEventDelivery, InstallExecutionError,
    InstallPersistencePort, InstallPlan, InstallReceipt, InstallReceiptRecord, InstallSchemaPort,
    InstallSeedOutcome, InstallSeedPort, InstallSessionRecord, InstallState,
    InstallVerificationOutcome, InstallVerificationPort, SeedExecutionError, SeedExecutionRequest,
    SeedModulePort, SeedPrincipalPort, SeedProfile, SeedTenant, SeedTenantPort, SeedTenantRequest,
    SeedUser, SeedUserRequest,
};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleLifecycleDbWriterError,
    ModuleLifecycleExecutionError, ModuleLifecycleToggleCommand,
};
use rustok_rbac::RbacRoleAssignmentDbWriter;
use rustok_tenant::{
    CreateTenantInput, PortActor, PortContext, TenantReadProjection, TenantReadRequest,
    TenantReadSelector, TenantService,
};
use sea_orm::{
    AccessMode, ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, Statement, TransactionTrait,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use url::Url;
use uuid::Uuid;

use crate::{InstallerDeployment, InstallerPersistenceService, entities::install_session};

async fn import_base_distribution(
    runtime: &DatabaseConnection,
    plan: &InstallPlan,
    public_key_base64: Option<&str>,
) -> Result<
    Option<rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    InstallExecutionError,
> {
    let Some(distribution) = plan.topology.distribution.as_ref() else {
        return Ok(None);
    };
    let Some(receipt) = distribution.bootstrap_receipt.as_deref() else {
        // An already admitted owner-ledger release needs no bootstrap import.
        return Ok(None);
    };
    let public_key_base64 = public_key_base64.ok_or_else(|| {
        InstallExecutionError::new(
            "signed base-distribution import requires a host-selected public key",
        )
    })?;
    let actor_id = plan.placement.instance_id;
    let idempotency_key =
        deterministic_bootstrap_idempotency_key(actor_id, receipt.payload.distribution_release_id);
    ModuleControlPlane::new(runtime.clone())
        .static_distribution_bootstrap(public_key_base64.to_owned())
        .import(
            rustok_modules::ModuleStaticDistributionBootstrapImportCommand {
                receipt: receipt.clone(),
                context: rustok_modules::ModuleCommandContext {
                    actor_id,
                    tenant_id: None,
                    trace_id: format!("installer:static-distribution-bootstrap:{idempotency_key}"),
                    correlation_id: idempotency_key,
                    idempotency_key,
                },
            },
        )
        .await
        .map(Some)
        .map_err(|error| {
            InstallExecutionError::new(format!(
                "failed to import signed base distribution into owner ledger: {error}"
            ))
        })
}

/// Reuse the static distribution owner's exact signed-receipt readback. Do
/// not accept a cached import acknowledgement, a matching artifact alone,
/// or an admitted release from another instance after migrations.
async fn verify_imported_base_distribution(
    runtime: &DatabaseConnection,
    plan: &InstallPlan,
    public_key_base64: Option<&str>,
    imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
) -> Result<Option<rustok_modules::ModuleStaticDistributionInstallBinding>, InstallExecutionError> {
    let distribution = plan.topology.distribution.as_ref().ok_or_else(|| {
        InstallExecutionError::new("install plan requires an admitted distribution binding")
    })?;
    distribution
        .validate_bootstrap_import(imported)
        .map_err(InstallExecutionError::new)?;
    let Some(receipt) = distribution.bootstrap_receipt.as_deref() else {
        return Ok(None);
    };
    let key = public_key_base64.ok_or_else(|| {
        InstallExecutionError::new("base-distribution readback requires a host-selected public key")
    })?;
    let owner =
        ModuleControlPlane::new(runtime.clone()).static_distribution_bootstrap(key.to_owned());
    let binding = tokio::time::timeout(
        Duration::from_secs(5),
        owner.resolve_imported_install_binding(receipt, plan.placement.instance_id),
    )
    .await
    .map_err(|_| InstallExecutionError::new("base-distribution owner readback timed out"))?
    .map_err(|error| {
        InstallExecutionError::new(format!("base-distribution owner readback refused: {error}"))
    })?;
    distribution
        .validate_bootstrap_readback(Some(&binding))
        .map_err(InstallExecutionError::new)?;
    Ok(Some(binding))
}

fn deterministic_bootstrap_idempotency_key(instance_id: Uuid, release_id: Uuid) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok:installer:bootstrap:");
    hasher.update(instance_id.as_bytes());
    hasher.update(release_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // Mark the deterministic identity as RFC 9562 custom version 8 rather
    // than allowing random-looking bytes to escape into the operation ledger.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn deterministic_seed_identity(domain: &str, value: &str) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok:installer:seed:");
    hasher.update(domain.as_bytes());
    hasher.update([0]);
    hasher.update(value.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// SeaORM implementation of database, schema and durable installer-state ports.
pub struct SeaOrmInstallerPorts;

impl SeaOrmInstallerPorts {
    pub fn event_delivery_available(profile: InstallEventDelivery) -> bool {
        installation_schema_for_profile(profile).is_compiled()
    }
}

/// Host-supplied settings authority embedded in the same compiled composition
/// that the installer binds to the independently admitted distribution.
/// This is not a transport DTO and must never be populated from request data.
pub struct InstallerStaticModuleSettings {
    composition: rustok_installer::InstallComposition,
    schemas: BTreeMap<String, Result<HashMap<String, rustok_settings::ModuleSettingSpec>, String>>,
}

impl InstallerStaticModuleSettings {
    pub fn new(
        composition: rustok_installer::InstallComposition,
        schemas: BTreeMap<
            String,
            Result<HashMap<String, rustok_settings::ModuleSettingSpec>, String>,
        >,
    ) -> Self {
        Self {
            composition,
            schemas,
        }
    }
}

/// Complete SeaORM adapter for the standalone installer executor. It is
/// intentionally independent of HTTP host state and verifies the same module
/// defaults used by the typed installer seed profile.
pub struct SeaOrmInstallerApplyPorts<'a> {
    registry: &'a rustok_core::ModuleRegistry,
    deployment: InstallerDeployment,
    demo_importer: Option<&'a dyn InstallDemoPort<DatabaseConnection>>,
    static_settings: Option<&'a InstallerStaticModuleSettings>,
}

impl<'a> SeaOrmInstallerApplyPorts<'a> {
    pub fn new(registry: &'a rustok_core::ModuleRegistry) -> Self {
        Self {
            registry,
            deployment: InstallerDeployment::default(),
            demo_importer: None,
            static_settings: None,
        }
    }

    pub fn with_deployment(mut self, deployment: InstallerDeployment) -> Self {
        self.deployment = deployment;
        self
    }
    pub fn with_static_settings(mut self, settings: &'a InstallerStaticModuleSettings) -> Self {
        self.static_settings = Some(settings);
        self
    }

    pub fn with_demo_importer(
        mut self,
        importer: &'a dyn InstallDemoPort<DatabaseConnection>,
    ) -> Self {
        self.demo_importer = Some(importer);
        self
    }
}

#[async_trait::async_trait]
impl InstallDatabasePort for SeaOrmInstallerApplyPorts<'_> {
    type Runtime = DatabaseConnection;

    async fn prepare_database(
        &self,
        plan: &InstallPlan,
        database_url: &str,
        options: &InstallApplyOptions,
    ) -> Result<InstallDatabaseReady<Self::Runtime>, InstallExecutionError> {
        InstallDatabasePort::prepare_database(&SeaOrmInstallerPorts, plan, database_url, options)
            .await
    }
}

#[async_trait::async_trait]
impl InstallSchemaPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    fn supports_event_delivery(&self, profile: InstallEventDelivery) -> bool {
        SeaOrmInstallerPorts::event_delivery_available(profile)
    }

    async fn apply_owner_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_owner_schema(&SeaOrmInstallerPorts, runtime).await
    }

    async fn apply_owner_schema_for_plan(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
    ) -> Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_owner_schema_for_plan(&SeaOrmInstallerPorts, runtime, plan).await
    }

    async fn apply_remaining_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_remaining_schema(&SeaOrmInstallerPorts, runtime).await
    }
}

#[async_trait::async_trait]
impl InstallBootstrapPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    async fn import_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
    ) -> Result<
        Option<rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
        InstallExecutionError,
    > {
        import_base_distribution(runtime, plan, public_key_base64).await
    }

    async fn verify_imported_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
        imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    ) -> Result<Option<rustok_modules::ModuleStaticDistributionInstallBinding>, InstallExecutionError>
    {
        verify_imported_base_distribution(runtime, plan, public_key_base64, imported).await
    }
}

#[async_trait::async_trait]
impl InstallPersistencePort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    async fn create_session(
        &self,
        runtime: &DatabaseConnection,
        session_id: Uuid,
        plan: &InstallPlan,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::create_session(&SeaOrmInstallerPorts, runtime, session_id, plan)
            .await
    }

    async fn acquire_lock(
        &self,
        runtime: &DatabaseConnection,
        session: InstallSessionRecord,
        owner: &str,
        ttl_secs: i64,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::acquire_lock(
            &SeaOrmInstallerPorts,
            runtime,
            session,
            owner,
            ttl_secs,
        )
        .await
    }

    async fn record_receipt(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        receipt: &InstallReceipt,
    ) -> Result<InstallReceiptRecord, InstallExecutionError> {
        InstallPersistencePort::record_receipt(&SeaOrmInstallerPorts, runtime, session, receipt)
            .await
    }

    async fn set_state(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        state: InstallState,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::set_state(&SeaOrmInstallerPorts, runtime, session, state).await
    }

    async fn set_tenant_id(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        tenant_id: Uuid,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::set_tenant_id(&SeaOrmInstallerPorts, runtime, session, tenant_id)
            .await
    }
}

#[async_trait::async_trait]
impl InstallSeedPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    async fn apply_seed(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
    ) -> Result<InstallSeedOutcome, InstallExecutionError> {
        let mut ports = SeaOrmInstallerBootstrapPorts::new(
            runtime.clone(),
            self.registry,
            plan.modules.enable.clone(),
        );
        if let Some(settings) = self.static_settings {
            ports = ports.with_static_settings_for_plan(settings, plan)?;
        }
        ports
            .apply_seed_profile(plan, "rustok-cli install apply")
            .await
    }
}

#[async_trait::async_trait]
impl InstallAdminPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    async fn provision_admin(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        tenant_id: Uuid,
        password: &str,
    ) -> Result<InstallAdminOutcome, InstallExecutionError> {
        SeaOrmInstallerBootstrapPorts::new(
            runtime.clone(),
            self.registry,
            plan.modules.enable.clone(),
        )
        .provision_admin(plan, tenant_id, password)
        .await
    }
}

#[async_trait::async_trait]
impl InstallDemoPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    fn supports_demo_import(&self) -> bool {
        self.demo_importer
            .is_some_and(|port| port.supports_demo_import())
    }

    async fn import_demo(
        &self,
        runtime: &DatabaseConnection,
        verified: &InstallVerificationOutcome,
    ) -> Result<InstallDemoOutcome, InstallExecutionError> {
        let importer = self
            .demo_importer
            .ok_or_else(|| InstallExecutionError::new("demo importer is unavailable"))?;
        importer.import_demo(runtime, verified).await
    }
}

#[async_trait::async_trait]
impl InstallVerificationPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    async fn verify_installation(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        tenant_id: Uuid,
    ) -> Result<InstallVerificationOutcome, InstallExecutionError> {
        verify_standalone_installation(runtime, plan, tenant_id, self.registry).await
    }
}

#[async_trait::async_trait]
impl InstallDeploymentPort<DatabaseConnection> for SeaOrmInstallerApplyPorts<'_> {
    fn supports_distribution_deployment(&self) -> bool {
        self.deployment.supports_distribution_deployment()
    }

    async fn verify_distribution_preparation(
        &self,
        request: &InstallDistributionPreparationRequest,
        database_url: &str,
    ) -> Result<InstallDistributionPreparation, InstallExecutionError> {
        self.deployment
            .verify_distribution_preparation(request, database_url)
            .await
    }

    async fn confirm_distribution_target(
        &self,
        runtime: &DatabaseConnection,
        request: &InstallDistributionPreparationRequest,
        preparation: &InstallDistributionPreparation,
    ) -> Result<(), InstallExecutionError> {
        self.deployment
            .confirm_distribution_target(runtime, request, preparation)
            .await
    }

    async fn deploy_distribution(
        &self,
        runtime: &DatabaseConnection,
        request: InstallDistributionDeploymentRequest,
    ) -> Result<InstallDistributionDeployment, InstallExecutionError> {
        self.deployment.deploy_distribution(runtime, request).await
    }
}

/// Shared SeaORM-backed seed and bootstrap adapter. Hosts supply the composed
/// module registry; auth, tenant, RBAC and module persistence stay with their
/// owning crates rather than being reimplemented by each host.
pub struct SeaOrmInstallerBootstrapPorts<'a> {
    db: DatabaseConnection,
    registry: &'a rustok_core::ModuleRegistry,
    defaults: Vec<String>,
    static_settings: Option<&'a InstallerStaticModuleSettings>,
}

impl<'a> SeaOrmInstallerBootstrapPorts<'a> {
    pub fn new(
        db: DatabaseConnection,
        registry: &'a rustok_core::ModuleRegistry,
        defaults: Vec<String>,
    ) -> Self {
        Self {
            db,
            registry,
            defaults,
            static_settings: None,
        }
    }

    /// Bind compile-time schema evidence to the already reviewed plan identity.
    /// The portable apply executor separately verifies the signed distribution
    /// and confirms the target before it reaches the seed step.
    pub fn with_static_settings_for_plan(
        mut self,
        settings: &'a InstallerStaticModuleSettings,
        plan: &InstallPlan,
    ) -> Result<Self, InstallExecutionError> {
        if plan.topology.composition.as_ref() != Some(&settings.composition) {
            return Err(InstallExecutionError::new(
                "installer settings schema composition does not match the reviewed plan",
            ));
        }
        self.static_settings = Some(settings);
        Ok(self)
    }

    pub async fn enabled_modules(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<String>, InstallExecutionError> {
        let mut modules = ModuleControlPlane::new(self.db.clone())
            .effective_policy(self.registry, self.defaults.clone())
            .resolve_enabled(tenant_id)
            .await
            .map_err(execution_error)?
            .into_iter()
            .collect::<Vec<_>>();
        modules.sort();
        Ok(modules)
    }

    pub async fn apply_seed_profile(
        &self,
        plan: &InstallPlan,
        actor: &str,
    ) -> Result<InstallSeedOutcome, InstallExecutionError> {
        if plan.environment.is_production() && plan.seed_profile == SeedProfile::Dev {
            return Err(InstallExecutionError::new(
                "development seed profile is not allowed for production installations",
            ));
        }

        if let Some(settings) = self.static_settings
            && plan.topology.composition.as_ref() != Some(&settings.composition)
        {
            return Err(InstallExecutionError::new(
                "installer settings schema composition does not match the reviewed plan",
            ));
        }

        verify_installation_publisher_profile(&self.db, requested_event_profile(plan))
            .await
            .map_err(execution_error)?;
        let enabled_modules = plan.modules.enable.clone();
        let outcome = rustok_installer::execute_seed_profile(
            SeedExecutionRequest {
                profile: if plan.seed_profile.imports_demo_data() {
                    SeedProfile::Minimal
                } else {
                    plan.seed_profile
                },
                tenant: SeedTenantRequest {
                    name: plan.tenant.name.clone(),
                    slug: plan.tenant.slug.clone(),
                    domain: None,
                },
                enabled_modules,
                disabled_modules: plan.modules.disable.clone(),
                admin: None,
                demo_customer_password: None,
                actor: actor.to_string(),
                seed_data_path: None,
                continue_on_content_error: false,
            },
            self,
            self,
            self,
            None,
        )
        .await
        .map_err(execution_error)?;
        Ok(InstallSeedOutcome {
            tenant_id: outcome.tenant.id,
            tenant_slug: outcome.tenant.slug,
            tenant_created: outcome.tenant.created,
            enabled_modules: outcome.enabled_modules,
            disabled_modules: outcome.disabled_modules,
            demo_customer_created: outcome
                .demo_customer
                .map(|user| user.created)
                .unwrap_or(false),
        })
    }

    pub async fn provision_admin(
        &self,
        plan: &InstallPlan,
        tenant_id: Uuid,
        password: &str,
    ) -> Result<rustok_installer::InstallAdminOutcome, InstallExecutionError> {
        let tx = self.db.begin().await.map_err(execution_error)?;
        let result: Result<rustok_installer::InstallAdminOutcome, InstallExecutionError> = async {
            let user = AuthUserBootstrapDbWriter::ensure_user_on(
                &tx,
                AuthUserBootstrapRequest {
                    tenant_id,
                    email: plan.admin.email.clone(),
                    name: "Super Admin".to_string(),
                    password: password.to_string(),
                    email_verified: true,
                },
            )
            .await
            .map_err(execution_error)?;
            ensure_installer_principal_role(
                &tx,
                tenant_id,
                &user,
                rustok_core::UserRole::SuperAdmin,
            )
            .await?;
            Ok(rustok_installer::InstallAdminOutcome {
                user_id: user.id,
                email: user.email,
                created: user.created,
            })
        }
        .await;

        match result {
            Ok(outcome) => {
                tx.commit().await.map_err(execution_error)?;
                Ok(outcome)
            }
            Err(error) => {
                tx.rollback().await.map_err(|rollback_error| {
                    InstallExecutionError::new(format!(
                        "installer admin provisioning failed: {error}; rollback failed: {rollback_error}"
                    ))
                })?;
                Err(error)
            }
        }
    }
}

#[async_trait::async_trait]
impl SeedTenantPort for SeaOrmInstallerBootstrapPorts<'_> {
    async fn ensure_seed_tenant(
        &self,
        request: SeedTenantRequest,
    ) -> Result<SeedTenant, SeedExecutionError> {
        let (_, events) = database_publisher(&self.db).await.map_err(seed_error)?;
        let (tenant, created) = TenantService::with_event_bus(self.db.clone(), events)
            .ensure_tenant(CreateTenantInput {
                name: request.name,
                slug: request.slug,
                domain: request.domain,
            })
            .await
            .map_err(seed_error)?;
        if !tenant.is_active {
            return Err(SeedExecutionError::Dependency(format!(
                "installer tenant `{}` is inactive; refusing to apply seed data",
                tenant.slug
            )));
        }
        // A composed Channel owner is baseline setup, not optional demo content.
        // Run even when ensure_tenant reused a site after a partial installation.
        if self.registry.contains("channel") {
            rustok_channel::ChannelService::new(self.db.clone())
                .ensure_initial_default_channel(tenant.id)
                .await
                .map_err(seed_error)?;
        }
        Ok(SeedTenant {
            id: tenant.id,
            slug: tenant.slug,
            created,
        })
    }
}

#[async_trait::async_trait]
impl SeedPrincipalPort for SeaOrmInstallerBootstrapPorts<'_> {
    async fn ensure_seed_principal(
        &self,
        request: SeedUserRequest,
        role: rustok_core::UserRole,
    ) -> Result<SeedUser, SeedExecutionError> {
        let tx = self.db.begin().await.map_err(seed_error)?;
        let result: Result<SeedUser, SeedExecutionError> = async {
            let user = AuthUserBootstrapDbWriter::ensure_user_on(
                &tx,
                AuthUserBootstrapRequest {
                    tenant_id: request.tenant_id,
                    email: request.email,
                    name: request.name,
                    password: request.password,
                    email_verified: role != rustok_core::UserRole::Customer,
                },
            )
            .await
            .map_err(seed_error)?;
            ensure_installer_principal_role(&tx, request.tenant_id, &user, role)
                .await
                .map_err(seed_error)?;
            Ok(SeedUser {
                id: user.id,
                email: user.email,
                created: user.created,
            })
        }
        .await;

        match result {
            Ok(user) => {
                tx.commit().await.map_err(seed_error)?;
                Ok(user)
            }
            Err(error) => {
                tx.rollback().await.map_err(|rollback_error| {
                    SeedExecutionError::Dependency(format!(
                        "seed principal provisioning failed: {error}; rollback failed: {rollback_error}"
                    ))
                })?;
                Err(error)
            }
        }
    }
}

#[async_trait::async_trait]
impl SeedModulePort for SeaOrmInstallerBootstrapPorts<'_> {
    async fn set_seed_module_enabled(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
        enabled: bool,
        actor: &str,
    ) -> Result<(), SeedExecutionError> {
        let actor_id = deterministic_seed_identity("actor", actor);
        let idempotency_key = deterministic_seed_identity(
            "module-toggle",
            &format!("{tenant_id}/{module_slug}/{enabled}/{actor}"),
        );
        let mut lifecycle = ModuleControlPlane::new(self.db.clone())
            .lifecycle(self.registry, self.defaults.clone());
        if enabled {
            // Only the checked executable composition can supply this schema.
            // Unknown evidence still fails closed; an explicit empty schema is
            // distinct from missing metadata. Journal replay remains immutable.
            let schema = self
                .static_settings
                .and_then(|settings| settings.schemas.get(module_slug))
                .cloned()
                .unwrap_or_else(|| {
                    Err(
                        "installer cannot resolve settings schema from the admitted static release"
                            .to_string(),
                    )
                });
            lifecycle =
                lifecycle.with_static_settings_schema_result(module_slug.to_string(), schema);
        }
        let context = ModuleCommandContext {
            actor_id,
            tenant_id: Some(tenant_id),
            trace_id: format!("installer:seed:{idempotency_key}"),
            correlation_id: idempotency_key,
            idempotency_key,
        };
        let original_revision = lifecycle
            .original_toggle_revision(tenant_id, module_slug, enabled, &context)
            .await
            .map_err(seed_error)?;
        let expected_revision = match original_revision {
            Some(revision) => revision,
            None => {
                lifecycle
                    .static_lifecycle_snapshot(tenant_id, module_slug)
                    .await
                    .map_err(seed_error)?
                    .revision
            }
        };
        let mut command = ModuleLifecycleToggleCommand {
            tenant_id,
            module_slug: module_slug.to_string(),
            enabled,
            context,
            expected_revision,
        };
        let result = lifecycle.toggle(command.clone()).await;
        if matches!(
            &result,
            Err(ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::IdempotencyConflict
            ))
        ) && original_revision.is_none()
        {
            // Another same-key command may have committed after our lookup.
            // Recover its immutable revision once; never substitute current state.
            command.expected_revision = lifecycle
                .original_toggle_revision(tenant_id, module_slug, enabled, &command.context)
                .await
                .map_err(seed_error)?
                .ok_or_else(|| {
                    SeedExecutionError::Dependency(
                        "seed lifecycle command conflicted without a durable receipt".to_string(),
                    )
                })?;
            lifecycle.toggle(command).await.map_err(seed_error)?;
        } else {
            result.map_err(seed_error)?;
        }
        let current = lifecycle
            .tenant_override_enabled(tenant_id, module_slug)
            .await
            .map_err(seed_error)?;
        if current != Some(enabled) {
            return Err(SeedExecutionError::Dependency(format!(
                "seed module `{module_slug}` no longer has the requested enablement intent"
            )));
        }
        Ok(())
    }
}

/// A new bootstrap principal and its role settle together. Auth replays
/// existing email identities without changing their credentials, so an
/// existing account cannot receive elevated privileges from installation.
async fn ensure_installer_principal_role(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    user: &AuthUserBootstrapRecord,
    role: rustok_core::UserRole,
) -> Result<(), InstallExecutionError> {
    if role != rustok_core::UserRole::Customer && !user.created {
        if role != rustok_core::UserRole::SuperAdmin {
            return Err(InstallExecutionError::new(
                "installer cannot grant an elevated role to an existing account",
            ));
        }
        let verified_id = verify_installer_admin_on(tx, tenant_id, &user.email)
            .await
            .map_err(|error| {
                InstallExecutionError::new(format!(
                    "installer cannot grant SuperAdmin to an existing account: {error}"
                ))
            })?;
        if verified_id != user.id {
            return Err(InstallExecutionError::new(
                "installer administrator identity changed during bootstrap verification",
            ));
        }
        return Ok(());
    }
    RbacRoleAssignmentDbWriter::assign_role_permissions_on(tx, tenant_id, user.id, role)
        .await
        .map_err(execution_error)
}

fn seed_error(error: impl std::fmt::Display) -> SeedExecutionError {
    SeedExecutionError::Dependency(error.to_string())
}

fn execution_error(error: impl std::fmt::Debug) -> InstallExecutionError {
    InstallExecutionError::new(format!("{error:?}"))
}

/// Verify the active Tenant, Auth identity and RBAC grants on one database
/// snapshot. This is an observation, not a repair or an activation fence.
pub async fn verify_installer_identity(
    db: &DatabaseConnection,
    plan: &InstallPlan,
    tenant_id: Uuid,
) -> Result<(TenantReadProjection, Uuid), InstallExecutionError> {
    let snapshot = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        DbBackend::Sqlite => db.begin().await,
        backend => {
            return Err(InstallExecutionError::new(format!(
                "installer identity verification does not support {backend:?}"
            )));
        }
    }
    .map_err(execution_error)?;

    let tenant = TenantService::read_tenant_on(
        &snapshot,
        PortContext::new(
            plan.tenant.slug.clone(),
            PortActor::service("rustok-installer.verify"),
            "und",
            format!("installer:verify:{}", plan.tenant.slug),
        )
        .with_deadline(Duration::from_secs(15)),
        TenantReadRequest {
            selector: TenantReadSelector::Slug(plan.tenant.slug.clone()),
            include_inactive: true,
        },
    )
    .await
    .map_err(execution_error)?;
    if tenant.id != tenant_id {
        return Err(InstallExecutionError::new(format!(
            "installer tenant slug `{}` resolved to unexpected tenant {}",
            plan.tenant.slug, tenant.id
        )));
    }

    if !tenant.is_active {
        return Err(InstallExecutionError::new(format!(
            "installer tenant `{}` is inactive",
            tenant.slug
        )));
    }

    let admin_user_id = verify_installer_admin_on(&snapshot, tenant.id, &plan.admin.email).await?;
    snapshot.commit().await.map_err(execution_error)?;
    Ok((tenant, admin_user_id))
}

/// Resolve an existing active tenant administrator for an operator-initiated starter import.
pub async fn verify_installer_admin(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    email: &str,
) -> Result<Uuid, InstallExecutionError> {
    let snapshot = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        DbBackend::Sqlite => db.begin().await,
        backend => {
            return Err(InstallExecutionError::new(format!(
                "installer administrator verification does not support {backend:?}"
            )));
        }
    }
    .map_err(execution_error)?;
    let id = verify_installer_admin_on(&snapshot, tenant_id, email).await?;
    snapshot.commit().await.map_err(execution_error)?;
    Ok(id)
}

async fn verify_installer_admin_on(
    snapshot: &DatabaseTransaction,
    tenant_id: Uuid,
    email: &str,
) -> Result<Uuid, InstallExecutionError> {
    let user = AuthUserBootstrapDbWriter::find_active_user_on(snapshot, tenant_id, email)
        .await
        .map_err(execution_error)?
        .ok_or_else(|| {
            InstallExecutionError::new("installer administrator is missing or inactive")
        })?;
    let role = rustok_core::UserRole::SuperAdmin;
    if !rustok_rbac::has_system_role_membership_on(snapshot, tenant_id, user.id, &role)
        .await
        .map_err(execution_error)?
    {
        return Err(InstallExecutionError::new(
            "installer administrator does not have the expected system SuperAdmin role",
        ));
    }
    let grants = rustok_rbac::resolve_persisted_permissions_on(snapshot, &tenant_id, &user.id)
        .await
        .map_err(execution_error)?;
    let required = rustok_core::Rbac::permissions_for_role(&role)
        .iter()
        .copied()
        .collect::<Vec<_>>();
    if !rustok_rbac::missing_permissions(&grants, &required).is_empty() {
        return Err(InstallExecutionError::new(
            "installer administrator is missing required SuperAdmin grants",
        ));
    }

    Ok(user.id)
}

async fn verify_standalone_installation(
    db: &DatabaseConnection,
    plan: &InstallPlan,
    tenant_id: Uuid,
    registry: &rustok_core::ModuleRegistry,
) -> Result<InstallVerificationOutcome, InstallExecutionError> {
    let (tenant, admin_user_id) = verify_installer_identity(db, plan, tenant_id).await?;
    let mut enabled_modules = ModuleControlPlane::new(db.clone())
        .effective_policy(registry, plan.modules.enable.clone())
        .resolve_enabled(tenant.id)
        .await
        .map_err(execution_error)?
        .into_iter()
        .collect::<Vec<_>>();
    enabled_modules.sort();

    Ok(InstallVerificationOutcome {
        tenant_id: tenant.id,
        tenant_slug: tenant.slug,
        admin_user_id,
        enabled_modules,
    })
}

fn requested_event_profile(plan: &InstallPlan) -> EventDeliveryProfile {
    match plan.topology.event_delivery {
        InstallEventDelivery::Outbox => EventDeliveryProfile::Outbox,
        InstallEventDelivery::Iggy => EventDeliveryProfile::Iggy,
    }
}

fn requested_installation_schema(plan: &InstallPlan) -> rustok_migrations::InstallationSchema {
    installation_schema_for_profile(plan.topology.event_delivery)
}

pub(crate) fn installation_schema_for_profile(
    profile: InstallEventDelivery,
) -> rustok_migrations::InstallationSchema {
    match profile {
        InstallEventDelivery::Outbox => rustok_migrations::InstallationSchema::Standard,
        InstallEventDelivery::Iggy => rustok_migrations::InstallationSchema::Iggy,
    }
}

#[async_trait::async_trait]
impl InstallDatabasePort for SeaOrmInstallerPorts {
    type Runtime = DatabaseConnection;

    async fn prepare_database(
        &self,
        plan: &InstallPlan,
        database_url: &str,
        options: &InstallApplyOptions,
    ) -> Result<InstallDatabaseReady<Self::Runtime>, InstallExecutionError> {
        if !Self::event_delivery_available(plan.topology.event_delivery) {
            return Err(InstallExecutionError::new(
                rustok_installer::EVENT_DELIVERY_UNAVAILABLE_MESSAGE,
            ));
        }
        if plan.topology.event_delivery == InstallEventDelivery::Iggy
            && (plan.database.engine != DatabaseEngine::Postgres || plan.database.create_if_missing)
        {
            return Err(InstallExecutionError::new(
                "Iggy installer requires an existing prepared PostgreSQL database",
            ));
        }
        let target = parse_database_target(&plan.database.engine, database_url)?;
        let mut created_database = false;
        if plan.database.create_if_missing {
            if plan.database.engine != DatabaseEngine::Postgres {
                return Err(InstallExecutionError::new(
                    "--create-database is only supported for postgres install plans",
                ));
            }
            let admin_url = options.pg_admin_url.as_deref().ok_or_else(|| {
                InstallExecutionError::new(
                    "pg_admin_url is required when create_if_missing is enabled",
                )
            })?;
            created_database = ensure_postgres_database(admin_url, &target).await?;
        }
        let runtime = Database::connect(database_url)
            .await
            .map_err(database_error)?;
        runtime
            .query_one_raw(Statement::from_string(
                runtime.get_database_backend(),
                "SELECT 1".to_string(),
            ))
            .await
            .map_err(database_error)?;
        // Verify the selected schema and durable writer before creating the
        // installer session or applying owner/remaining schema.
        rustok_migrations::installation_inventory(
            &runtime,
            Some(requested_installation_schema(plan)),
        )
        .await
        .map_err(database_error)?;
        verify_installation_publisher_profile(&runtime, requested_event_profile(plan))
            .await
            .map_err(execution_error)?;
        Ok(InstallDatabaseReady {
            runtime,
            database_name: target.database_name,
            created_database,
        })
    }
}

#[async_trait::async_trait]
impl InstallSchemaPort<DatabaseConnection> for SeaOrmInstallerPorts {
    fn supports_event_delivery(&self, profile: InstallEventDelivery) -> bool {
        Self::event_delivery_available(profile)
    }

    async fn apply_owner_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> Result<(), InstallExecutionError> {
        rustok_migrations::apply_installer_owner_schema(runtime)
            .await
            .map_err(database_error)
    }

    async fn apply_owner_schema_for_plan(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
    ) -> Result<(), InstallExecutionError> {
        verify_installation_publisher_profile(runtime, requested_event_profile(plan))
            .await
            .map_err(execution_error)?;
        rustok_migrations::apply_installer_owner_schema_for(
            runtime,
            Some(requested_installation_schema(plan)),
        )
        .await
        .map_err(database_error)
    }

    async fn apply_remaining_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> Result<(), InstallExecutionError> {
        rustok_migrations::apply_installer_remaining_schema(runtime)
            .await
            .map_err(database_error)
    }
}

#[async_trait::async_trait]
impl InstallBootstrapPort<DatabaseConnection> for SeaOrmInstallerPorts {
    async fn import_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
    ) -> Result<
        Option<rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
        InstallExecutionError,
    > {
        import_base_distribution(runtime, plan, public_key_base64).await
    }

    async fn verify_imported_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
        imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    ) -> Result<Option<rustok_modules::ModuleStaticDistributionInstallBinding>, InstallExecutionError>
    {
        verify_imported_base_distribution(runtime, plan, public_key_base64, imported).await
    }
}

#[async_trait::async_trait]
impl InstallPersistencePort<DatabaseConnection> for SeaOrmInstallerPorts {
    async fn create_session(
        &self,
        runtime: &DatabaseConnection,
        session_id: Uuid,
        plan: &InstallPlan,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallerPersistenceService::new(runtime.clone())
            .create_session_with_id(session_id, plan, None, None)
            .await
            .map(session_record)
            .map_err(database_error)
    }
    async fn acquire_lock(
        &self,
        runtime: &DatabaseConnection,
        session: InstallSessionRecord,
        owner: &str,
        ttl_secs: i64,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        let persistence = InstallerPersistenceService::new(runtime.clone());
        let model = persistence
            .get_session(session.id)
            .await
            .map_err(database_error)?
            .ok_or_else(|| {
                InstallExecutionError::new(format!("install session {} not found", session.id))
            })?;
        persistence
            .acquire_lock(model, owner, chrono::Duration::seconds(ttl_secs.max(1)))
            .await
            .map(session_record)
            .map_err(database_error)
    }
    async fn record_receipt(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        receipt: &InstallReceipt,
    ) -> Result<InstallReceiptRecord, InstallExecutionError> {
        InstallerPersistenceService::new(runtime.clone())
            .record_receipt(session, receipt)
            .await
            .map(|model| InstallReceiptRecord {
                id: model.id,
                input_checksum: model.input_checksum,
            })
            .map_err(database_error)
    }
    async fn set_state(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        state: InstallState,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallerPersistenceService::new(runtime.clone())
            .set_state(session, state)
            .await
            .map(session_record)
            .map_err(database_error)
    }
    async fn set_tenant_id(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        tenant_id: Uuid,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        InstallerPersistenceService::new(runtime.clone())
            .set_tenant_id(session, tenant_id)
            .await
            .map(session_record)
            .map_err(database_error)
    }
}

fn session_record(model: install_session::Model) -> InstallSessionRecord {
    InstallSessionRecord {
        id: model.id,
        tenant_id: model.tenant_id,
        status: model.status,
        attempt_generation: model.attempt_generation,
        lock_owner: model.lock_owner,
        lock_expires_at: model.lock_expires_at,
    }
}
fn database_error(error: impl std::fmt::Display) -> InstallExecutionError {
    InstallExecutionError::new(error.to_string())
}

struct DatabaseTarget {
    database_name: Option<String>,
    username: Option<String>,
    password: Option<String>,
}
fn parse_database_target(
    engine: &DatabaseEngine,
    database_url: &str,
) -> Result<DatabaseTarget, InstallExecutionError> {
    if *engine == DatabaseEngine::Sqlite {
        return Ok(DatabaseTarget {
            database_name: None,
            username: None,
            password: None,
        });
    }
    let parsed = Url::parse(database_url).map_err(database_error)?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql") {
        return Err(InstallExecutionError::new(format!(
            "postgres install plan requires postgres URL, got `{}`",
            parsed.scheme()
        )));
    }
    let database_name = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| {
            InstallExecutionError::new("postgres database URL must include a database name")
        })?
        .to_string();
    if parsed.username().trim().is_empty() {
        return Err(InstallExecutionError::new(
            "postgres database URL must include a username",
        ));
    }
    Ok(DatabaseTarget {
        database_name: Some(database_name),
        username: Some(parsed.username().to_string()),
        password: parsed.password().map(ToString::to_string),
    })
}
async fn ensure_postgres_database(
    admin_url: &str,
    target: &DatabaseTarget,
) -> Result<bool, InstallExecutionError> {
    let database_name = target
        .database_name
        .as_deref()
        .ok_or_else(|| InstallExecutionError::new("postgres database name is required"))?;
    let username = target
        .username
        .as_deref()
        .ok_or_else(|| InstallExecutionError::new("postgres username is required"))?;
    let password = target.password.as_deref().unwrap_or_default();
    let admin = Database::connect(admin_url).await.map_err(database_error)?;
    let role_exists = admin
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT 1 FROM pg_roles WHERE rolname = {}",
                quote_literal(username)
            ),
        ))
        .await
        .map_err(database_error)?
        .is_some();
    if !role_exists {
        admin
            .execute_raw(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    "CREATE ROLE {} LOGIN PASSWORD {}",
                    quote_ident(username),
                    quote_literal(password)
                ),
            ))
            .await
            .map_err(database_error)?;
    }
    let database_exists = admin
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT 1 FROM pg_database WHERE datname = {}",
                quote_literal(database_name)
            ),
        ))
        .await
        .map_err(database_error)?
        .is_some();
    if database_exists {
        return Ok(false);
    }
    admin
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "CREATE DATABASE {} OWNER {}",
                quote_ident(database_name),
                quote_ident(username)
            ),
        ))
        .await
        .map_err(database_error)?;
    Ok(true)
}
fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
