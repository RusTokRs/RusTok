mod mutation;
mod query;
mod types;

use async_graphql::{Context, Result};
use rustok_api::{AuthContext, Permission};

pub use mutation::WorkflowMutation;
pub use query::WorkflowQuery;
pub use types::*;

pub(crate) const MODULE_SLUG: &str = "workflow";

pub(crate) fn require_workflow_permission<'a>(
    ctx: &'a Context<'_>,
    permissions: &[Permission],
    message: &str,
) -> Result<&'a AuthContext> {
    let auth = rustok_api::graphql::require_graphql_auth(ctx, permissions, message)?;
    if auth.tenant_id != ctx.data::<rustok_api::TenantContext>()?.id {
        return Err(async_graphql::Error::new("The active tenant changed"));
    }
    Ok(auth)
}

async fn control_engine(
    ctx: &Context<'_>,
    permission: Permission,
) -> Result<(uuid::Uuid, crate::WorkflowEngine)> {
    rustok_api::graphql::require_module_enabled(ctx, MODULE_SLUG).await?;
    let (db, tenant) = rustok_api::graphql::extract_graphql_context(ctx)?;
    require_workflow_permission(ctx, &[permission], "Workflow permission required")?;
    let extensions = ctx.data::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()?;
    Ok((
        tenant.id,
        crate::WorkflowEngine::new(db.clone())
            .with_event_bus(
                ctx.data_opt::<rustok_core::events::TransactionalEventBus>()
                    .cloned(),
            )
            .with_extensions(extensions),
    ))
}
