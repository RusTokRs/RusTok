use async_graphql::{Context, Error, Object, Result};
use rustok_api::graphql::GraphqlRuntimeInputs;
use rustok_core::{MigrationSource, ModuleRuntimeExtensions, RusToKModule};
use rustok_rbac_ports::{
    NativePermissionDecisionHandle, NativePermissionKey, embedded::NativePermissionDeclarations,
};
use sea_orm_migration::MigrationTrait;

pub struct NativeClassifieds;

impl MigrationSource for NativeClassifieds {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

impl RusToKModule for NativeClassifieds {
    fn slug(&self) -> &'static str {
        "external_classifieds"
    }
    fn name(&self) -> &'static str {
        "Independent native RBAC fixture"
    }
    fn description(&self) -> &'static str {
        "Disposable native RBAC boundary evidence"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        NativePermissionDeclarations::register(extensions, &["approve"])
    }
}

#[derive(Default)]
pub struct NativeRbacHttpQuery;

#[Object]
impl NativeRbacHttpQuery {
    async fn rbac_fixture_approval_allowed(&self, ctx: &Context<'_>) -> Result<bool> {
        let runtime = ctx.data::<GraphqlRuntimeInputs>()?;
        let port = runtime
            .shared_get::<NativePermissionDecisionHandle>()
            .ok_or_else(|| Error::new("native decision port is missing"))?;
        let key = NativePermissionKey::new("external_classifieds", "approve")
            .expect("fixture has canonical key");
        port.0
            .allows(&key)
            .await
            .map_err(|_| Error::new("native authority denied"))
    }
}
