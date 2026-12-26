use std::sync::Arc;

use rustok_api::module_policy::SharedModuleEffectivePolicyReader;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

/// Keep the REST and Leptos fixtures sensitive to a grant change during a request sequence.
pub fn reader(db: &DatabaseConnection) -> SharedModuleEffectivePolicyReader {
    SharedModuleEffectivePolicyReader(Arc::new(FixturePolicy(db.clone())))
}

struct FixturePolicy(DatabaseConnection);

#[async_trait::async_trait]
impl rustok_api::module_policy::ModuleEffectivePolicyReader for FixturePolicy {
    async fn resolve(
        &self,
        tenant: Uuid,
    ) -> Result<
        rustok_api::ModuleEffectivePolicyView,
        rustok_api::module_policy::ModuleEffectivePolicyReaderError,
    > {
        use rustok_api::module_policy::{
            ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReaderError,
            ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView,
        };
        let enabled = rustok_api::is_tenant_module_enabled(&self.0, tenant, "blog")
            .await
            .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)?;
        Ok(ModuleEffectivePolicyView {
            policy_revision: "fixture".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "blog".into(),
                enabled,
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                policy_revision: "fixture".into(),
                denial_reasons: vec![],
            }],
        })
    }
}
