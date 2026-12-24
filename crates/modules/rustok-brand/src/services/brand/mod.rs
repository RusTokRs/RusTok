mod commands;
mod public_ports;
mod queries;
mod repository;

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_media_ports::MediaPublicImageProvider;
use sea_orm::DatabaseConnection;
use std::time::Duration;
use uuid::Uuid;

use crate::{
    dto::{
        BrandCategoryDto, BrandDto, BrandFilter, BrandListResponse, CreateBrandInput,
        UpdateBrandInput,
    },
    error::{BrandError, BrandResult},
    ports::{BrandPort, BrandReadPort},
};

#[derive(Clone)]
pub struct BrandService {
    db: DatabaseConnection,
    logo_provider: Option<MediaPublicImageProvider>,
    event_bus: rustok_core::events::TransactionalEventBus,
    actor_id: Option<Uuid>,
}

impl BrandService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            logo_provider: None,
            event_bus: rustok_core::events::TransactionalEventBus::read_only(),
            actor_id: None,
        }
    }

    /// The host supplies a transactional publisher for lifecycle mutations.
    pub fn with_event_bus(
        mut self,
        event_bus: rustok_core::events::TransactionalEventBus,
        actor_id: Option<Uuid>,
    ) -> Self {
        self.event_bus = event_bus;
        self.actor_id = actor_id;
        self
    }

    async fn publish_lifecycle(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        event: rustok_events::BrandLifecycleEvent,
    ) -> BrandResult<()> {
        self.event_bus
            .append_contract_in_tx(txn, tenant_id, self.actor_id, event)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Brand lifecycle publication failed");
                BrandError::Outbox("Brand lifecycle publisher is unavailable".into())
            })
    }

    pub fn with_logo_provider(mut self, provider: Option<MediaPublicImageProvider>) -> Self {
        self.logo_provider = provider;
        self
    }

    async fn validate_logo(&self, tenant_id: Uuid, logo: Option<Uuid>) -> BrandResult<()> {
        let Some(media_id) = logo else { return Ok(()) };
        if media_id.is_nil() {
            return Err(BrandError::InvalidLogo);
        }
        let provider = self
            .logo_provider
            .as_ref()
            .ok_or(BrandError::LogoUnavailable)?
            .port();
        let timeout = Duration::from_secs(2);
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("brand-logo-validation"),
            "und",
            Uuid::new_v4().to_string(),
        )
        .with_deadline(timeout);
        let asset = tokio::time::timeout(
            timeout,
            provider.get_public_image_asset(context, media_id, None),
        )
        .await
        .map_err(|_| BrandError::LogoUnavailable)?
        .map_err(|error| match error.kind {
            PortErrorKind::NotFound | PortErrorKind::Validation | PortErrorKind::Forbidden => {
                BrandError::InvalidLogo
            }
            _ => BrandError::LogoUnavailable,
        })?;
        if crate::brand_logo_public_url(tenant_id, media_id, &asset).is_none() {
            return Err(BrandError::InvalidLogo);
        }
        Ok(())
    }
}

#[async_trait]
impl BrandPort for BrandService {
    async fn get_brand(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<&str>,
    ) -> BrandResult<BrandDto> {
        Self::get_brand(self, tenant_id, id, locale).await
    }

    async fn get_brand_by_slug(
        &self,
        tenant_id: Uuid,
        slug: &str,
        locale: Option<&str>,
    ) -> BrandResult<BrandDto> {
        Self::get_brand_by_slug(self, tenant_id, slug, locale).await
    }

    async fn list_brands(
        &self,
        tenant_id: Uuid,
        filter: BrandFilter,
        page: u64,
        per_page: u64,
        locale: Option<&str>,
    ) -> BrandResult<BrandListResponse> {
        Self::list_brands(self, tenant_id, filter, page, per_page, locale).await
    }

    async fn create_brand(
        &self,
        tenant_id: Uuid,
        input: CreateBrandInput,
    ) -> BrandResult<BrandDto> {
        Self::create_brand(self, tenant_id, input).await
    }

    async fn update_brand(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateBrandInput,
    ) -> BrandResult<BrandDto> {
        Self::update_brand(self, tenant_id, id, input).await
    }

    async fn delete_brand(&self, tenant_id: Uuid, id: Uuid) -> BrandResult<()> {
        Self::delete_brand(self, tenant_id, id).await
    }

    async fn assign_brand_category(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
        category_id: Uuid,
        is_featured: bool,
    ) -> BrandResult<()> {
        Self::assign_brand_category(self, tenant_id, brand_id, category_id, is_featured).await
    }

    async fn unassign_brand_category(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
        category_id: Uuid,
    ) -> BrandResult<()> {
        Self::unassign_brand_category(self, tenant_id, brand_id, category_id).await
    }

    async fn list_categories_for_brand(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
    ) -> BrandResult<Vec<BrandCategoryDto>> {
        Self::list_categories_for_brand(self, tenant_id, brand_id).await
    }
}

#[async_trait]
impl BrandReadPort for BrandService {
    async fn storefront_directory(
        &self,
        tenant_id: Uuid,
        locale: &str,
        search: Option<&str>,
    ) -> BrandResult<crate::dto::StorefrontBrandDirectory> {
        Self::storefront_directory(self, tenant_id, locale, search).await
    }

    async fn validate_brand_ids(
        &self,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
    ) -> BrandResult<Vec<Uuid>> {
        Self::validate_brand_ids(self, tenant_id, brand_ids).await
    }

    async fn get_brand(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<&str>,
    ) -> BrandResult<Option<BrandDto>> {
        match Self::get_brand(self, tenant_id, id, locale).await {
            Ok(b) => Ok(Some(b)),
            Err(crate::error::BrandError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn get_brands_batch(
        &self,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
        locale: Option<&str>,
    ) -> BrandResult<Vec<BrandDto>> {
        Self::get_brands_batch(self, tenant_id, brand_ids, locale).await
    }

    async fn list_brands_for_category(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: Option<&str>,
    ) -> BrandResult<Vec<BrandDto>> {
        Self::list_brands_for_category(self, tenant_id, category_id, locale).await
    }
}

/// Selects the Brand owner for a native shared-transaction composition.
pub fn in_process_brand_reference_port()
-> std::sync::Arc<dyn rustok_brand_ports::BrandReferenceReadPort<sea_orm::DatabaseTransaction>> {
    std::sync::Arc::new(queries::NativeBrandReferenceReader)
}
