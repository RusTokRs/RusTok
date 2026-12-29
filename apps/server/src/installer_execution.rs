use rustok_installer::{
    InstallAdminOutcome, InstallAdminPort, InstallApplyOptions, InstallApplyOutput,
    InstallBootstrapPort, InstallDatabasePort, InstallDatabaseReady, InstallDemoOutcome,
    InstallDemoPort, InstallExecutionError, InstallExecutor, InstallPersistencePort, InstallPlan,
    InstallReceipt, InstallReceiptRecord, InstallSchemaPort, InstallSeedOutcome, InstallSeedPort,
    InstallSessionRecord, InstallState, InstallVerificationOutcome, InstallVerificationPort,
};
use rustok_installer_persistence::{
    InstallerDeployment, InstallerStaticModuleSettings, SeaOrmInstallerBootstrapPorts,
    SeaOrmInstallerPorts, verify_installer_identity,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::services::effective_module_policy::EffectiveModulePolicyService;

/// HTTP-host adapter for the portable installer executor contract.
#[derive(Clone)]
pub struct ServerInstallExecutor {
    ports: ServerInstallerPorts,
}

impl ServerInstallExecutor {
    pub fn new(registry: rustok_core::ModuleRegistry, deployment: InstallerDeployment) -> Self {
        Self {
            ports: ServerInstallerPorts {
                registry,
                deployment,
            },
        }
    }
}

#[async_trait::async_trait]
impl InstallExecutor for ServerInstallExecutor {
    async fn apply(
        &self,
        plan: InstallPlan,
        options: InstallApplyOptions,
    ) -> std::result::Result<InstallApplyOutput, InstallExecutionError> {
        rustok_installer::execute_install_apply(&self.ports, plan, options).await
    }
}

/// Host composition supplies the module registry; every SeaORM mutation is
/// delegated to the reusable installer persistence adapter.
#[derive(Clone)]
struct ServerInstallerPorts {
    registry: rustok_core::ModuleRegistry,
    deployment: InstallerDeployment,
}

#[async_trait::async_trait]
impl rustok_installer::InstallDeploymentPort<DatabaseConnection> for ServerInstallerPorts {
    fn supports_distribution_deployment(&self) -> bool {
        rustok_installer::InstallDeploymentPort::supports_distribution_deployment(&self.deployment)
    }

    async fn verify_distribution_preparation(
        &self,
        request: &rustok_installer::InstallDistributionPreparationRequest,
        database_url: &str,
    ) -> std::result::Result<rustok_installer::InstallDistributionPreparation, InstallExecutionError>
    {
        rustok_installer::InstallDeploymentPort::verify_distribution_preparation(
            &self.deployment,
            request,
            database_url,
        )
        .await
    }

    async fn confirm_distribution_target(
        &self,
        runtime: &DatabaseConnection,
        request: &rustok_installer::InstallDistributionPreparationRequest,
        preparation: &rustok_installer::InstallDistributionPreparation,
    ) -> Result<(), InstallExecutionError> {
        rustok_installer::InstallDeploymentPort::confirm_distribution_target(
            &self.deployment,
            runtime,
            request,
            preparation,
        )
        .await
    }

    async fn deploy_distribution(
        &self,
        runtime: &DatabaseConnection,
        request: rustok_installer::InstallDistributionDeploymentRequest,
    ) -> std::result::Result<rustok_installer::InstallDistributionDeployment, InstallExecutionError>
    {
        rustok_installer::InstallDeploymentPort::deploy_distribution(
            &self.deployment,
            runtime,
            request,
        )
        .await
    }
}

#[async_trait::async_trait]
impl InstallDatabasePort for ServerInstallerPorts {
    type Runtime = DatabaseConnection;

    async fn prepare_database(
        &self,
        plan: &InstallPlan,
        database_url: &str,
        options: &InstallApplyOptions,
    ) -> std::result::Result<InstallDatabaseReady<Self::Runtime>, InstallExecutionError> {
        InstallDatabasePort::prepare_database(&SeaOrmInstallerPorts, plan, database_url, options)
            .await
    }
}

#[async_trait::async_trait]
impl InstallSchemaPort<DatabaseConnection> for ServerInstallerPorts {
    fn supports_event_delivery(&self, profile: rustok_installer::InstallEventDelivery) -> bool {
        SeaOrmInstallerPorts::event_delivery_available(profile)
    }

    async fn apply_owner_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> std::result::Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_owner_schema(&SeaOrmInstallerPorts, runtime).await
    }

    async fn apply_owner_schema_for_plan(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
    ) -> std::result::Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_owner_schema_for_plan(&SeaOrmInstallerPorts, runtime, plan).await
    }

    async fn apply_remaining_schema(
        &self,
        runtime: &DatabaseConnection,
    ) -> std::result::Result<(), InstallExecutionError> {
        InstallSchemaPort::apply_remaining_schema(&SeaOrmInstallerPorts, runtime).await
    }
}

#[async_trait::async_trait]
impl InstallBootstrapPort<DatabaseConnection> for ServerInstallerPorts {
    async fn import_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
    ) -> std::result::Result<
        Option<rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
        InstallExecutionError,
    > {
        InstallBootstrapPort::import_base_distribution(
            &SeaOrmInstallerPorts,
            runtime,
            plan,
            public_key_base64,
        )
        .await
    }

    async fn verify_imported_base_distribution(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        public_key_base64: Option<&str>,
        imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    ) -> std::result::Result<
        Option<rustok_modules::ModuleStaticDistributionInstallBinding>,
        InstallExecutionError,
    > {
        InstallBootstrapPort::verify_imported_base_distribution(
            &SeaOrmInstallerPorts,
            runtime,
            plan,
            public_key_base64,
            imported,
        )
        .await
    }
}

#[async_trait::async_trait]
impl InstallPersistencePort<DatabaseConnection> for ServerInstallerPorts {
    async fn create_session(
        &self,
        runtime: &DatabaseConnection,
        session_id: Uuid,
        plan: &InstallPlan,
    ) -> std::result::Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::create_session(&SeaOrmInstallerPorts, runtime, session_id, plan)
            .await
    }

    async fn acquire_lock(
        &self,
        runtime: &DatabaseConnection,
        session: InstallSessionRecord,
        owner: &str,
        ttl_secs: i64,
    ) -> std::result::Result<InstallSessionRecord, InstallExecutionError> {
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
    ) -> std::result::Result<InstallReceiptRecord, InstallExecutionError> {
        InstallPersistencePort::record_receipt(&SeaOrmInstallerPorts, runtime, session, receipt)
            .await
    }

    async fn set_state(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        state: InstallState,
    ) -> std::result::Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::set_state(&SeaOrmInstallerPorts, runtime, session, state).await
    }

    async fn set_tenant_id(
        &self,
        runtime: &DatabaseConnection,
        session: &InstallSessionRecord,
        tenant_id: Uuid,
    ) -> std::result::Result<InstallSessionRecord, InstallExecutionError> {
        InstallPersistencePort::set_tenant_id(&SeaOrmInstallerPorts, runtime, session, tenant_id)
            .await
    }
}

#[async_trait::async_trait]
impl InstallSeedPort<DatabaseConnection> for ServerInstallerPorts {
    async fn apply_seed(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
    ) -> std::result::Result<InstallSeedOutcome, InstallExecutionError> {
        let composition = rustok_distribution::composition_identity();
        let static_settings = InstallerStaticModuleSettings::new(
            rustok_installer::InstallComposition {
                revision: composition.revision,
                hash: composition.hash,
            },
            rustok_distribution::compiled_module_settings_schemas(),
        );
        SeaOrmInstallerBootstrapPorts::new(
            runtime.clone(),
            &self.registry,
            plan.modules.enable.clone(),
        )
        .with_static_settings_for_plan(&static_settings, plan)?
        .apply_seed_profile(plan, "installer")
        .await
    }
}

#[async_trait::async_trait]
impl InstallAdminPort<DatabaseConnection> for ServerInstallerPorts {
    async fn provision_admin(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        tenant_id: Uuid,
        password: &str,
    ) -> std::result::Result<InstallAdminOutcome, InstallExecutionError> {
        SeaOrmInstallerBootstrapPorts::new(
            runtime.clone(),
            &self.registry,
            plan.modules.enable.clone(),
        )
        .provision_admin(plan, tenant_id, password)
        .await
    }
}

#[async_trait::async_trait]
impl InstallDemoPort<DatabaseConnection> for ServerInstallerPorts {
    fn supports_demo_import(&self) -> bool {
        true
    }

    async fn import_demo(
        &self,
        runtime: &DatabaseConnection,
        verified: &InstallVerificationOutcome,
    ) -> Result<InstallDemoOutcome, InstallExecutionError> {
        let (_, event_bus) = rustok_events_module::database_publisher(runtime)
            .await
            .map_err(|error| InstallExecutionError::new(error.to_string()))?;
        let engine = rustok_starter::StarterEngine::new(runtime.clone(), event_bus);
        #[cfg(feature = "mod-pages")]
        let engine = if verified
            .enabled_modules
            .iter()
            .any(|slug| slug == "page_builder")
        {
            let host = self
                .registry
                .build_runtime_extensions()
                .map_err(|error| InstallExecutionError::new(error.to_string()))?
                .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(runtime.clone()));
            engine.with_page_builder_host(&host)
        } else {
            engine
        };

        #[cfg(feature = "mod-blog")]
        let engine = engine.with_blog_taxonomy_port(
            rustok_content_orchestration::in_process_blog_taxonomy_port(runtime.clone()),
        );
        #[cfg(feature = "mod-forum")]
        let engine = engine
            .with_forum_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.clone(),
            ))
            .with_forum_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(
                flex::in_process_attached_values_transaction_port(
                    flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                        .map_err(|error| InstallExecutionError::new(error.to_string()))?,
                ),
            )));
        let mut security = rustok_core::SecurityContext::system();
        security.user_id = Some(verified.admin_user_id);
        let (eligible_modules, report) = engine
            .import_enabled_defaults(verified.tenant_id, &security, &verified.enabled_modules)
            .await
            .map_err(|error| InstallExecutionError::new(error.to_string()))?;
        Ok(InstallDemoOutcome {
            eligible_modules,
            report: serde_json::to_value(report)
                .map_err(|error| InstallExecutionError::new(error.to_string()))?,
        })
    }
}

#[async_trait::async_trait]
impl InstallVerificationPort<DatabaseConnection> for ServerInstallerPorts {
    async fn verify_installation(
        &self,
        runtime: &DatabaseConnection,
        plan: &InstallPlan,
        tenant_id: Uuid,
    ) -> std::result::Result<InstallVerificationOutcome, InstallExecutionError> {
        let (tenant, admin_user_id) = verify_installer_identity(runtime, plan, tenant_id).await?;
        let enabled_modules =
            EffectiveModulePolicyService::list_enabled(runtime, &self.registry, tenant.id)
                .await
                .map_err(|error| {
                    InstallExecutionError::new(format!(
                        "failed to verify installer module enablement: {error}"
                    ))
                })?;
        Ok(InstallVerificationOutcome {
            tenant_id: tenant.id,
            tenant_slug: tenant.slug,
            admin_user_id,
            enabled_modules,
        })
    }
}
