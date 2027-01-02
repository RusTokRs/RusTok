use std::sync::Arc;

use sea_orm::DatabaseConnection;

use rustok_core::ModuleRegistry;
use rustok_core::events::TransactionalEventWriter;
use rustok_modules::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleControlPlane,
    ModuleLifecycleDbWriterError, ModuleLifecycleSettingsCommand, StaticSettingsPreparation,
};

use crate::modules::ManifestManager;
use crate::services::module_lifecycle::{
    ModuleLifecycleStateSnapshot, UpdateModuleSettingsError, map_lifecycle_writer_settings_error,
    prepare_module_settings_write,
};
use crate::services::platform_composition::PlatformCompositionService;

/// Server-owned boundary for applying one previously reviewed module-rollout
/// settings transition without overwriting a concurrent tenant settings or
/// enablement change. Authorization and promotion-review evidence stay with the
/// caller; this service only normalizes the reviewed snapshots and performs the
/// owner CAS.
pub struct ModuleRolloutPromotionSettingsService;

#[derive(Clone, Debug)]
pub enum ModuleRolloutPromotionSettingsOutcome {
    Updated(ModuleLifecycleStateSnapshot),
    Conflict,
}

impl ModuleRolloutPromotionSettingsService {
    #[tracing::instrument(
        skip(db, events, registry, context, expected_settings, settings),
        fields(
            tenant_id = %tenant_id,
            module_slug = %module_slug,
            expected_revision = %expected_revision
        ),
        err
    )]
    pub async fn update_if_current(
        db: &DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        context: ModuleCommandContext,
        expected_revision: u64,
        module_slug: &str,
        expected_enabled: bool,
        expected_settings: serde_json::Value,
        settings: serde_json::Value,
    ) -> Result<ModuleRolloutPromotionSettingsOutcome, UpdateModuleSettingsError> {
        if !expected_settings.is_object() || !settings.is_object() {
            return Err(UpdateModuleSettingsError::InvalidSettings);
        }

        // The expected snapshot is compared to the exact persisted document.
        let prepared = match prepare_module_settings_write(
            db,
            registry,
            ModuleLifecycleSettingsCommand {
                tenant_id,
                module_slug: module_slug.to_owned(),
                settings,
                context,
                expected_revision,
                expected_enabled: Some(expected_enabled),
                expected_settings: Some(expected_settings),
            },
        )
        .await
        {
            Ok(StaticSettingsPreparation::Replay(state)) => {
                return Ok(ModuleRolloutPromotionSettingsOutcome::Updated(state.into()));
            }
            Ok(StaticSettingsPreparation::Write(prepared)) => prepared,
            Err(UpdateModuleSettingsError::SettingsSnapshotConflict) => {
                return Ok(ModuleRolloutPromotionSettingsOutcome::Conflict);
            }
            Err(error) => return Err(error),
        };

        let manifest = PlatformCompositionService::active_manifest(db)
            .await
            .map_err(|error| UpdateModuleSettingsError::Policy(error.to_string()))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        let infrastructure =
            ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
        let writer = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites);
        let state = writer
            .update_prepared_static_settings(&prepared, prepared.settings().clone(), &[])
            .await;

        match state {
            Ok(state) => Ok(ModuleRolloutPromotionSettingsOutcome::Updated(state.into())),
            Err(ModuleLifecycleDbWriterError::SettingsSnapshotConflict) => {
                Ok(ModuleRolloutPromotionSettingsOutcome::Conflict)
            }
            Err(error) => match map_lifecycle_writer_settings_error(error) {
                UpdateModuleSettingsError::SettingsSnapshotConflict => {
                    Ok(ModuleRolloutPromotionSettingsOutcome::Conflict)
                }
                error => Err(error),
            },
        }
    }
}
