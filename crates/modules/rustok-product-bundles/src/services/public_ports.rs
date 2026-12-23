//! Owner implementations of the portable Bundles boundary.
use crate::{
    BundleCommandContext, BundleCommandError, BundlePort, BundleResult, BundleService,
    bundle_command_error,
};
use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_product_bundles_ports::*;
use std::time::Duration;
use uuid::Uuid;

fn tenant(context: &PortContext) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "product_bundle.tenant_invalid",
                "Product bundle tenant is invalid",
            )
        })
}

fn deadline(context: &PortContext, policy: PortCallPolicy) -> Result<Duration, PortError> {
    context.require_policy(policy)?;
    let ms = context.deadline_ms.unwrap_or_default();
    if !(1..=30_000).contains(&ms) {
        return Err(PortError::validation(
            "product_bundle.deadline_invalid",
            "Product bundle deadline must be bounded",
        ));
    }
    Ok(Duration::from_millis(ms))
}

fn write_context(context: &PortContext) -> Result<BundleCommandContext<'_>, PortError> {
    let tenant_id = tenant(context)?;
    let actor_id = if context.actor.kind == PortActorKind::User {
        Some(
            Uuid::parse_str(&context.actor.id)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(|| {
                    PortError::validation(
                        "product_bundle.actor_invalid",
                        "Product bundle actor is invalid",
                    )
                })?,
        )
    } else {
        None
    };
    let key = context
        .idempotency_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            PortError::validation(
                "product_bundle.key_required",
                "Product bundle command identity is required",
            )
        })?;
    Ok(BundleCommandContext::new(tenant_id, actor_id, key))
}

fn command_error(error: BundleCommandError) -> PortError {
    match error {
        BundleCommandError::Domain(error) => bundle_command_error(&error),
        BundleCommandError::Receipt(error) => error,
    }
}

async fn command<T>(
    budget: Duration,
    future: impl std::future::Future<Output = Result<T, BundleCommandError>>,
) -> Result<T, PortError> {
    tokio::time::timeout(budget, future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "product_bundle.command_timeout",
                "Product bundle command outcome is unknown; retry with the same identity",
            )
        })?
        .map_err(command_error)
}

async fn read<T>(
    budget: Duration,
    future: impl std::future::Future<Output = BundleResult<T>>,
) -> Result<T, PortError> {
    tokio::time::timeout(budget, future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "product_bundle.read_timeout",
                "Product bundle data is temporarily unavailable",
            )
        })?
        .map_err(|error| bundle_command_error(&error))
}

#[async_trait]
impl ProductBundlesReadPort for BundleService {
    async fn get_bundle(
        &self,
        context: PortContext,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<BundleDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?;
        let tenant_id = tenant(&context)?;
        read(
            budget,
            BundlePort::get_bundle(self, tenant_id, id, locale.as_deref()),
        )
        .await
    }
    async fn get_bundle_by_slug(
        &self,
        context: PortContext,
        slug: String,
        locale: Option<String>,
    ) -> Result<BundleDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?;
        let tenant_id = tenant(&context)?;
        read(
            budget,
            BundlePort::get_bundle_by_slug(self, tenant_id, &slug, locale.as_deref()),
        )
        .await
    }
    async fn list_bundles(
        &self,
        context: PortContext,
        filter: BundleFilter,
        page: u64,
        per_page: u64,
        locale: Option<String>,
    ) -> Result<BundleListResponse, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?;
        let tenant_id = tenant(&context)?;
        read(
            budget,
            BundlePort::list_bundles(self, tenant_id, filter, page, per_page, locale.as_deref()),
        )
        .await
    }
    async fn get_owned_bundle_for_product(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<BundleDto>, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?;
        let tenant_id = tenant(&context)?;
        read(
            budget,
            BundlePort::get_owned_bundle_for_product(
                self,
                tenant_id,
                product_id,
                locale.as_deref(),
            ),
        )
        .await
    }
}

#[async_trait]
impl ProductBundlesWritePort for BundleService {
    async fn create_bundle(
        &self,
        context: PortContext,
        input: CreateBundleInput,
    ) -> Result<BundleDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.create_bundle_idempotent(write_context(&context)?, input),
        )
        .await
    }
    async fn update_bundle(
        &self,
        context: PortContext,
        id: Uuid,
        input: UpdateBundleInput,
    ) -> Result<BundleDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.update_bundle_idempotent(write_context(&context)?, id, input),
        )
        .await
    }
    async fn delete_bundle(&self, context: PortContext, id: Uuid) -> Result<(), PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.delete_bundle_idempotent(write_context(&context)?, id),
        )
        .await
    }
    async fn add_bundle_item(
        &self,
        context: PortContext,
        bundle_id: Uuid,
        item: BundleItemInput,
    ) -> Result<BundleItemDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.add_bundle_item_idempotent(write_context(&context)?, bundle_id, item),
        )
        .await
    }
    async fn remove_bundle_item(
        &self,
        context: PortContext,
        bundle_id: Uuid,
        item_id: Uuid,
    ) -> Result<(), PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.remove_bundle_item_idempotent(write_context(&context)?, bundle_id, item_id),
        )
        .await
    }
}
