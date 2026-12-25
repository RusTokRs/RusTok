//! Owner adapters for the canonical Brand contracts.
use super::BrandService;
use crate::{BrandError, BrandReadPort, BrandResult};
use async_trait::async_trait;
use rustok_api::{Permission, PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_brand_ports::*;
use rustok_outbox_storage::idempotency;
use serde::{Serialize, de::DeserializeOwned};
use std::{future::Future, time::Duration};
use uuid::Uuid;

fn tenant(context: &PortContext) -> Result<Uuid, PortError> {
    context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| PortError::validation("brand.tenant_invalid", "Brand tenant is invalid"))
}
fn budget(context: &PortContext, policy: PortCallPolicy) -> Result<Duration, PortError> {
    context.require_policy(policy)?;
    let ms = context.deadline_ms.unwrap_or_default();
    if !(1..=30_000).contains(&ms) {
        return Err(PortError::validation(
            "brand.deadline_invalid",
            "Brand deadline must be bounded",
        ));
    }
    Ok(Duration::from_millis(ms))
}
fn domain_error(error: &BrandError) -> PortError {
    match error {
        BrandError::NotFound(_) | BrandError::SlugNotFound(_) => {
            PortError::not_found("brand.not_found", "Brand was not found")
        }
        BrandError::SlugAlreadyExists(_) => {
            PortError::conflict("brand.slug_conflict", "Brand slug already exists")
        }
        BrandError::InvalidInput(_) => {
            PortError::validation("brand.invalid_input", "Invalid Brand request")
        }
        BrandError::InvalidLogo => PortError::validation(
            "brand.logo_invalid",
            "Choose an available public image from Media in this store for the brand logo",
        ),
        BrandError::LogoUnavailable => PortError::unavailable(
            "brand.logo_unavailable",
            "The brand logo could not be checked. Try again when Media is available",
        ),
        BrandError::Receipt(error) => error.clone(),
        BrandError::Database(_) | BrandError::Outbox(_) => {
            tracing::error!(%error, "Brand owner unavailable");
            PortError::unavailable(
                "brand.unavailable",
                "Brand service is temporarily unavailable",
            )
        }
    }
}
async fn read<T>(
    context: &PortContext,
    future: impl Future<Output = BrandResult<T>>,
) -> Result<T, PortError> {
    tokio::time::timeout(budget(context, PortCallPolicy::read())?, future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "brand.read_timeout",
                "Brand data is temporarily unavailable",
            )
        })?
        .map_err(|error| domain_error(&error))
}

#[async_trait]
impl BrandCatalogReadPort for BrandService {
    async fn get_brand(
        &self,
        context: PortContext,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<BrandDto>, PortError> {
        read(
            &context,
            BrandReadPort::get_brand(self, tenant(&context)?, id, locale.as_deref()),
        )
        .await
    }
    async fn get_brand_by_slug(
        &self,
        context: PortContext,
        slug: String,
        locale: Option<String>,
    ) -> Result<Option<BrandDto>, PortError> {
        let tenant_id = tenant(&context)?;
        read(&context, async {
            match self
                .get_brand_by_slug(tenant_id, &slug, locale.as_deref())
                .await
            {
                Ok(value) => Ok(Some(value)),
                Err(BrandError::SlugNotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }
    async fn list_brands(
        &self,
        context: PortContext,
        filter: BrandFilter,
        page: u64,
        per_page: u64,
        locale: Option<String>,
    ) -> Result<BrandListResponse, PortError> {
        read(
            &context,
            self.list_brands(tenant(&context)?, filter, page, per_page, locale.as_deref()),
        )
        .await
    }
    async fn validate_brand_ids(
        &self,
        context: PortContext,
        brand_ids: Vec<Uuid>,
    ) -> Result<BrandReferenceAdmission, PortError> {
        let tenant_id = tenant(&context)?;
        let brand_ids = read(&context, self.validate_brand_ids(tenant_id, &brand_ids)).await?;
        Ok(BrandReferenceAdmission {
            tenant_id,
            brand_ids,
        })
    }
    async fn get_brands_batch(
        &self,
        context: PortContext,
        brand_ids: Vec<Uuid>,
        locale: Option<String>,
    ) -> Result<Vec<BrandDto>, PortError> {
        read(
            &context,
            self.get_brands_batch(tenant(&context)?, &brand_ids, locale.as_deref()),
        )
        .await
    }
    async fn list_brands_for_category(
        &self,
        context: PortContext,
        category_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<BrandDto>, PortError> {
        read(
            &context,
            self.list_brands_for_category(tenant(&context)?, category_id, locale.as_deref()),
        )
        .await
    }
    async fn storefront_directory(
        &self,
        context: PortContext,
        search: Option<String>,
    ) -> Result<BrandDirectorySnapshot, PortError> {
        let tenant_id = tenant(&context)?;
        let directory = read(
            &context,
            self.storefront_directory(tenant_id, &context.locale, search.as_deref()),
        )
        .await?;
        Ok(BrandDirectorySnapshot {
            tenant_id,
            directory,
        })
    }
}

impl BrandService {
    // The admitted caller is the source of actor identity, not service-global
    // mutable state. Receipt completion is inside the mutation transaction.
    async fn receipt<T, F, Fut>(
        &self,
        context: PortContext,
        operation: &'static str,
        request: serde_json::Value,
        execute: F,
    ) -> Result<T, PortError>
    where
        F: FnOnce(BrandService, Uuid, idempotency::Lease) -> Fut + Send,
        Fut: Future<Output = BrandResult<T>> + Send,
        T: Serialize + DeserializeOwned + Send,
    {
        let duration = budget(&context, PortCallPolicy::write())?;
        let tenant_id = tenant(&context)?;
        let actor = context
            .actor
            .id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .filter(|_| context.actor.kind == PortActorKind::User)
            .ok_or_else(|| {
                PortError::forbidden("brand.actor_invalid", "A Brand administrator is required")
            })?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == &Permission::PRODUCTS_MANAGE.to_string())
        {
            return Err(PortError::forbidden(
                "brand.write_forbidden",
                "Brand management permission is required",
            ));
        }
        let key = context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation("brand.key_required", "Brand command identity is required")
        })?;
        let request = serde_json::json!({"actor": actor, "request": request});
        let mut owner = self.clone();
        owner.actor_id = Some(actor);
        tokio::time::timeout(duration, async {
            let lease = match idempotency::admit(
                &self.db,
                idempotency::OwnerOperationScope::Tenant(tenant_id),
                "brand",
                key,
                operation,
                &request,
            )
            .await?
            {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return serde_json::from_value(value).map_err(|_| {
                        PortError::invariant_violation(
                            "brand.receipt_invalid",
                            "Brand receipt is inconsistent",
                        )
                    });
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
            match execute(owner, tenant_id, lease).await {
                Ok(value) => Ok(value),
                Err(error) => {
                    let public = domain_error(&error);
                    // Storage/receipt errors may have uncertain outcomes; don't
                    // overwrite another lease or persist a false terminal result.
                    if !public.retryable && !matches!(error, BrandError::Receipt(_)) {
                        idempotency::fail(&self.db, lease, &public).await?;
                    }
                    Err(public)
                }
            }
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "brand.command_timeout",
                "Brand command outcome is unknown; retry with the same identity",
            )
        })?
    }
}

#[async_trait]
impl BrandCatalogWritePort for BrandService {
    async fn create_brand(
        &self,
        context: PortContext,
        input: CreateBrandInput,
    ) -> Result<BrandDto, PortError> {
        let request = serde_json::json!({"input": &input});
        self.receipt(
            context,
            "create_brand",
            request,
            move |owner, tenant_id, lease| async move {
                owner
                    .create_brand_with_receipt(tenant_id, input, Some(lease))
                    .await
            },
        )
        .await
    }
    async fn update_brand(
        &self,
        context: PortContext,
        id: Uuid,
        input: UpdateBrandInput,
    ) -> Result<BrandDto, PortError> {
        let request = serde_json::json!({"id": id, "input": &input});
        self.receipt(
            context,
            "update_brand",
            request,
            move |owner, tenant_id, lease| async move {
                owner
                    .update_brand_with_receipt(tenant_id, id, input, Some(lease))
                    .await
            },
        )
        .await
    }
    async fn delete_brand(&self, context: PortContext, id: Uuid) -> Result<(), PortError> {
        self.receipt(
            context,
            "delete_brand",
            serde_json::json!({"id": id}),
            move |owner, tenant_id, lease| async move {
                owner
                    .delete_brand_with_receipt(tenant_id, id, Some(lease))
                    .await
            },
        )
        .await
    }
}
