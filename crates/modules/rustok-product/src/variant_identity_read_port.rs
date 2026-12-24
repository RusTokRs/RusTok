/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Small Product-owned SKU identity projection for price/identity consumers.
//! This is not a public merchandising/visibility read or a SKU reservation.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use uuid::Uuid;

pub use rustok_product_ports::{
    MAX_VARIANT_IDENTITY_BATCH, ProductVariantIdentitiesRequest, ProductVariantIdentityListRequest,
    ProductVariantIdentityReadPort, ProductVariantIdentitySnapshot,
    validate_product_variant_identity_list_response, validate_variant_identities_response,
};

use crate::CatalogService;
use crate::entities::{product, product_variant};

#[async_trait]
impl ProductVariantIdentityReadPort for CatalogService {
    async fn read_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentitiesRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        rustok_product_ports::validate_variant_identities_request(&request)?;
        let tenant_id = context
            .tenant_id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "product.tenant_id_invalid",
                    "variant identity reads require a non-nil tenant UUID",
                )
            })?;
        let variants = product_variant::Entity::find()
            .select_only()
            .column(product_variant::Column::Id)
            .column(product_variant::Column::ProductId)
            .inner_join(product::Entity)
            .filter(product_variant::Column::TenantId.eq(tenant_id))
            .filter(product::Column::TenantId.eq(tenant_id))
            .filter(product_variant::Column::Id.is_in(request.variant_ids.clone()))
            .limit((MAX_VARIANT_IDENTITY_BATCH + 1) as u64)
            .into_tuple::<(Uuid, Uuid)>()
            .all(self.database())
            .await
            .map_err(|_| {
                tracing::error!(
                    owner = "rustok_product",
                    owner_operation = "read_variant_identities",
                    requested_count = request.variant_ids.len(),
                    correlation_id_length = context.correlation_id.chars().count(),
                    database_failure = true,
                    "Product SKU identity projection storage failed"
                );
                PortError::unavailable(
                    "product.variant_identity_unavailable",
                    "SKU identity verification is temporarily unavailable",
                )
            })?;
        if variants
            .iter()
            .any(|(variant, product)| variant.is_nil() || product.is_nil())
        {
            return Err(PortError::invariant_violation(
                "product.variant_identity_invalid_data",
                "Stored SKU identity data is invalid",
            ));
        }
        let identities = variants.into_iter().collect::<BTreeMap<_, _>>();
        if identities.len() != request.variant_ids.len() {
            return Err(PortError::new(
                PortErrorKind::NotFound,
                "product.variant_identity_missing",
                "one or more SKUs were not found in the current tenant",
                false,
            ));
        }
        if let Some(product_id) = request.product_id
            && identities.values().any(|owner| *owner != product_id)
        {
            return Err(PortError::validation(
                "product.variant_product_mismatch",
                "one or more SKUs do not belong to the requested product",
            ));
        }
        request
            .variant_ids
            .into_iter()
            .map(|variant_id| {
                let product_id = identities.get(&variant_id).copied().ok_or_else(|| {
                    PortError::invariant_violation(
                        "product.variant_identity_incomplete",
                        "SKU identity verification could not be completed safely",
                    )
                })?;
                Ok(ProductVariantIdentitySnapshot {
                    tenant_id,
                    product_id,
                    variant_id,
                })
            })
            .collect()
    }
    async fn list_product_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentityListRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = context
            .tenant_id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "product.tenant_id_invalid",
                    "a non-nil tenant UUID is required",
                )
            })?;
        let max_products = crate::MAX_PUBLISHED_PRODUCTS_PER_PAGE as usize;
        if request.product_ids.len() > max_products
            || request.product_ids.iter().any(Uuid::is_nil)
            || request
                .product_ids
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                != request.product_ids.len()
        {
            return Err(PortError::validation(
                "product.variant_identity_page_invalid",
                "request unique Product identities within the Product page limit",
            ));
        }
        if request.product_ids.is_empty() {
            return Ok(Vec::new());
        }
        let products = product::Entity::find()
            .select_only()
            .column(product::Column::Id)
            .filter(product::Column::TenantId.eq(tenant_id))
            .filter(product::Column::Id.is_in(request.product_ids.clone()))
            .into_tuple::<Uuid>()
            .all(self.database())
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "product.variant_identity_unavailable",
                    "SKU identity verification is temporarily unavailable",
                )
            })?;
        if products.len() != request.product_ids.len() {
            return Err(PortError::new(
                PortErrorKind::NotFound,
                "product.variant_identity_product_missing",
                "one or more Products were not found in the current tenant",
                false,
            ));
        }
        // The row probe follows this actual page, not the maximum 48-Product page size.
        let max_variants = request.product_ids.len() * MAX_VARIANT_IDENTITY_BATCH;
        let variants = product_variant::Entity::find()
            .select_only()
            .column(product_variant::Column::Id)
            .column(product_variant::Column::ProductId)
            .filter(product_variant::Column::TenantId.eq(tenant_id))
            .filter(product_variant::Column::ProductId.is_in(request.product_ids))
            .limit((max_variants + 1) as u64)
            .into_tuple::<(Uuid, Uuid)>()
            .all(self.database())
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "product.variant_identity_unavailable",
                    "SKU identity verification is temporarily unavailable",
                )
            })?;
        let mut counts = BTreeMap::<Uuid, usize>::new();
        for (variant_id, product_id) in &variants {
            if variant_id.is_nil() || product_id.is_nil() {
                return Err(PortError::invariant_violation(
                    "product.variant_identity_invalid_data",
                    "Stored SKU identity data is invalid",
                ));
            }
            *counts.entry(*product_id).or_default() += 1;
        }
        if variants.len() > max_variants
            || counts
                .values()
                .any(|count| *count > MAX_VARIANT_IDENTITY_BATCH)
        {
            return Err(PortError::new(
                PortErrorKind::Conflict,
                "product.variant_identity_page_limit",
                "Product SKU counts exceed the identity page bound",
                false,
            ));
        }
        Ok(variants
            .into_iter()
            .map(|(variant_id, product_id)| ProductVariantIdentitySnapshot {
                tenant_id,
                product_id,
                variant_id,
            })
            .collect())
    }
}

// Publication is a separate optional capability: the identity port above
// deliberately returns draft and archived SKU identities for administrative writes.
#[async_trait]
impl rustok_product_ports::ProductVariantPublicationReadPort for CatalogService {
    async fn read_variant_publication(
        &self,
        context: PortContext,
        request: rustok_product_ports::ProductVariantPublicationRequest,
    ) -> Result<Option<rustok_product_ports::ProductVariantPublicationSnapshot>, PortError> {
        use rustok_product_ports::{
            ProductVariantPublicationSnapshot, validate_variant_publication_request,
        };
        let tenant_id = validate_variant_publication_request(&context, &request)?;
        // One Product-owned statement: identity, lifecycle and Channel visibility
        // cannot come from different observations. No foreign owner/stock call.
        let read = product_variant::Entity::find()
            .select_only()
            .column(product_variant::Column::Id)
            .column(product_variant::Column::ProductId)
            .column(product::Column::Status)
            .column(product::Column::PublishedAt)
            .column(product::Column::Metadata)
            .inner_join(product::Entity)
            .filter(product_variant::Column::TenantId.eq(tenant_id))
            .filter(product::Column::TenantId.eq(tenant_id))
            .filter(product_variant::Column::Id.eq(request.variant_id))
            .into_tuple::<(
                Uuid,
                Uuid,
                product::ProductStatus,
                Option<chrono::DateTime<chrono::FixedOffset>>,
                serde_json::Value,
            )>()
            .one(self.database());
        let row = tokio::time::timeout(
            std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default()),
            read,
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "product.variant_publication_timeout",
                "SKU publication verification timed out",
            )
        })?
        .map_err(|_| {
            PortError::unavailable(
                "product.variant_publication_unavailable",
                "SKU publication verification is temporarily unavailable",
            )
        })?;
        let Some((variant_id, product_id, status, published_at, metadata)) = row else {
            return Ok(None);
        };
        let proof = ProductVariantPublicationSnapshot {
            tenant_id,
            product_id,
            variant_id,
            channel_slug: request.channel_slug.clone(),
            published_in_channel: status == product::ProductStatus::Active
                && published_at.is_some()
                && rustok_product_ports::channel_visibility::is_metadata_visible_for_public_channel(
                    &metadata,
                    Some(&request.channel_slug),
                ),
        };
        rustok_product_ports::validate_variant_publication_response(&context, &request, &proof)?;
        Ok(Some(proof))
    }
}
