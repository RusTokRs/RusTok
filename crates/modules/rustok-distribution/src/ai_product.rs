use std::sync::Arc;

use rustok_ai::product_catalog::{
    AiProductCatalogAccess, AiProductCopyUpdate, AiProductCopyWriter, AiProductReadRequest,
    AiProductReader, AiProductSnapshot, AiProductTranslation,
};
use rustok_api::{HostRuntimeContext, Patch, Permission, PortContext, PortError};
use rustok_product::{
    ProductCatalogCommandProfile, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime,
};
use rustok_product_ports::{
    ProductCatalogCommandPort, ProductCatalogReadPort, ProductProjectionRequest,
    dto::{ProductResponse, ProductTranslationInput, UpdateProductInput},
};
use uuid::Uuid;

use super::ai_integration::{Admission, Integration};
use rustok_ai::product_catalog::SharedAiProductCatalogFactory;

pub(super) fn register(
    extensions: &mut rustok_core::ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    if extensions.contains::<SharedAiProductCatalogFactory>() {
        return Err(rustok_core::Error::Validation(
            "AI product factory is already registered".into(),
        ));
    }
    extensions.insert(SharedAiProductCatalogFactory(catalog_access));
    Ok(())
}

pub(crate) fn catalog_access(context: &HostRuntimeContext) -> Option<AiProductCatalogAccess> {
    let admission = Admission::from_host(context, Integration::Product)?;
    let read = context.shared_get::<ProductCatalogReadRuntime>()?;
    let command = context
        .shared_get::<ProductCatalogCommandRuntime>()
        .filter(|command| {
            // A predecessor revision must come from the write authority. The
            // host uses one configured endpoint for both external profiles.
            matches!(
                (read.profile(), command.profile()),
                (
                    ProductCatalogReadProfile::EmbeddedNative,
                    ProductCatalogCommandProfile::EmbeddedNative
                ) | (
                    ProductCatalogReadProfile::External,
                    ProductCatalogCommandProfile::External
                )
            )
        });
    Some(AiProductCatalogAccess {
        reader: Arc::new(CatalogReader {
            admission: admission.clone(),
            owner: read.read_port(),
        }),
        writer: command.map(|command| {
            Arc::new(CatalogCopyWriter {
                admission,
                owner: command.command_port(),
            }) as Arc<dyn AiProductCopyWriter>
        }),
    })
}

const COPY_PERMISSIONS: &[Permission] = &[Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE];

struct CatalogReader {
    admission: Admission,
    owner: Arc<dyn ProductCatalogReadPort>,
}

struct CatalogCopyWriter {
    admission: Admission,
    owner: Arc<dyn ProductCatalogCommandPort>,
}

#[async_trait::async_trait]
impl AiProductReader for CatalogReader {
    async fn read_product_projection(
        &self,
        context: PortContext,
        permissions: &[Permission],
        request: AiProductReadRequest,
    ) -> Result<AiProductSnapshot, PortError> {
        let (tenant, _) = self
            .admission
            .admit_request(&context, permissions, &[Permission::PRODUCTS_READ])
            .await?;
        let product_id = request.product_id;
        let response = self
            .owner
            .read_product_projection(
                context,
                ProductProjectionRequest {
                    product_id,
                    locale: request.locale,
                    fallback_locale: request.fallback_locale,
                },
            )
            .await?;
        checked_projection(tenant, product_id, response)
    }
}

#[async_trait::async_trait]
impl AiProductCopyWriter for CatalogCopyWriter {
    async fn check_copy_admission(
        &self,
        context: &PortContext,
        permissions: &[Permission],
    ) -> Result<(), PortError> {
        self.admission
            .admit_request(context, permissions, COPY_PERMISSIONS)
            .await
            .map(|_| ())
    }

    async fn update_product_copy(
        &self,
        context: PortContext,
        permissions: &[Permission],
        update: AiProductCopyUpdate,
    ) -> Result<AiProductSnapshot, PortError> {
        // A tenant may disable the integration during provider execution.
        let (tenant, _) = self
            .admission
            .admit_request(&context, permissions, COPY_PERMISSIONS)
            .await?;
        let product_id = update.product_id;
        let response = self
            .owner
            .update_product(context, product_id, copy_input(update))
            .await?;
        checked_projection(tenant, product_id, response)
    }
}

pub(crate) fn copy_input(update: AiProductCopyUpdate) -> UpdateProductInput {
    UpdateProductInput {
        attribute_values: Vec::new(),
        translations: Some(
            update
                .translations
                .into_iter()
                .map(|translation| ProductTranslationInput {
                    locale: translation.locale,
                    title: translation.title,
                    handle: translation.handle,
                    description: translation.description,
                    meta_title: translation.meta_title,
                    meta_description: translation.meta_description,
                })
                .collect(),
        ),
        seller_id: Patch::Keep,
        vendor: Patch::Keep,
        product_type: Patch::Keep,
        shipping_profile_slug: Patch::Keep,
        primary_category_id: Patch::Keep,
        brands: None,
        tags: None,
        metadata: None,
        status: None,
        expected_revision: Some(update.expected_revision),
    }
}

fn checked_projection(
    tenant: Uuid,
    product_id: Uuid,
    product: ProductResponse,
) -> Result<AiProductSnapshot, PortError> {
    if product.tenant_id != tenant || product.id != product_id {
        return Err(PortError::unavailable(
            "ai_product.owner_scope_mismatch",
            "The Product owner returned an unexpected projection",
        ));
    }
    Ok(project(product))
}

fn project(product: ProductResponse) -> AiProductSnapshot {
    AiProductSnapshot {
        id: product.id,
        revision: product.revision,
        status: format!("{:?}", product.status).to_lowercase(),
        vendor: product.vendor,
        product_type: product.product_type,
        shipping_profile_slug: product.shipping_profile_slug,
        tags: product.tags,
        translations: product
            .translations
            .into_iter()
            .map(|translation| AiProductTranslation {
                locale: translation.locale,
                title: translation.title,
                handle: translation.handle,
                description: translation.description,
                meta_title: translation.meta_title,
                meta_description: translation.meta_description,
            })
            .collect(),
    }
}

#[cfg(test)]
#[path = "ai_product_tests.rs"]
mod tests;
