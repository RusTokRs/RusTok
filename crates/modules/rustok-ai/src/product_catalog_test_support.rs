//! Test adapters for exercising AI against real Product ports without a distribution.

use std::sync::Arc;

use rustok_api::{Patch, Permission, PortContext, PortError};
use rustok_product_ports::{
    ProductCatalogCommandPort, ProductCatalogReadPort, ProductProjectionRequest,
    dto::{ProductResponse, ProductTranslationInput, UpdateProductInput},
};

use crate::product_catalog::{
    AiProductCopyUpdate, AiProductCopyWriter, AiProductReadRequest, AiProductReader,
    AiProductSnapshot, AiProductTranslation,
};

pub(crate) fn reader(owner: Arc<dyn ProductCatalogReadPort>) -> Arc<dyn AiProductReader> {
    Arc::new(TestReader(owner))
}

pub(crate) fn writer(owner: Arc<dyn ProductCatalogCommandPort>) -> Arc<dyn AiProductCopyWriter> {
    Arc::new(TestWriter(owner))
}

struct TestReader(Arc<dyn ProductCatalogReadPort>);
struct TestWriter(Arc<dyn ProductCatalogCommandPort>);

#[async_trait::async_trait]
impl AiProductReader for TestReader {
    async fn read_product_projection(
        &self,
        context: PortContext,
        _: &[Permission],
        request: AiProductReadRequest,
    ) -> Result<AiProductSnapshot, PortError> {
        self.0
            .read_product_projection(
                context,
                ProductProjectionRequest {
                    product_id: request.product_id,
                    locale: request.locale,
                    fallback_locale: request.fallback_locale,
                },
            )
            .await
            .map(project)
    }
}

#[async_trait::async_trait]
impl AiProductCopyWriter for TestWriter {
    async fn check_copy_admission(
        &self,
        _: &PortContext,
        _: &[Permission],
    ) -> Result<(), PortError> {
        Ok(())
    }

    async fn update_product_copy(
        &self,
        context: PortContext,
        _: &[Permission],
        update: AiProductCopyUpdate,
    ) -> Result<AiProductSnapshot, PortError> {
        self.0
            .update_product(
                context,
                update.product_id,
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
                },
            )
            .await
            .map(project)
    }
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
