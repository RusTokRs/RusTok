/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::time::Duration;

use crate::attached_values::{ProductAttachedValuesWritePort, validate_attached_values_patch};
use crate::{
    FilteredPublishedProductsRequest, LegacyStorefrontHttpProductsRequest,
    LegacyStorefrontProductList, LegacyStorefrontProductsRequest, ProductAttachedValuesReadPort,
    ProductCatalogCommandPort, ProductCatalogReadPort, ProductProjectionRequest,
    ProductStorefrontHttpReadPort, ProductVariantIdentitiesRequest,
    ProductVariantIdentityListRequest, ProductVariantIdentityReadPort,
    ProductVariantIdentitySnapshot, PublishedProductsRequest, StorefrontCatalogFacet,
    StorefrontCatalogFacetsRequest, StorefrontProductList, StorefrontProductProjectionRequest,
    StorefrontVariantProductProjectionRequest, VariantProductProjectionRequest,
    dto::{
        AddProductImageInput, CreateProductInput, CreateVariantInput, ProductImageResponse,
        ProductResponse, SetVariantAxesInput, UpdateProductImageInput, UpdateProductInput,
        UpdateVariantInput, VariantAxesPreviewResponse, VariantAxisConfigResponse, VariantResponse,
    },
};
use crate::{
    ProductLocaleReplayEntry, ProductLocaleReplayKey, ProductLocaleReplayPage,
    ProductLocaleReplayPort, ProductLocaleReplayScan, ProductVariantReplayEntry,
    ProductVariantReplayPage, ProductVariantReplayPort, ProductVariantReplayScan,
};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError, PortErrorKind};
use serde::{Serialize, de::DeserializeOwned};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request, Status};
use uuid::Uuid;

use super::auth::{AUTHORIZATION_METADATA, TENANT_ID_METADATA};
use super::payloads::{
    DeleteVariantPayload, ProductIdPayload, ProductImageIdPayload, ProductInputPayload,
    ReadAttachedValuesPayload, ReorderProductImagesPayload, UpdateProductImagePayload,
    VariantInputPayload,
};
use super::proto::JsonRequest;
use super::proto::product_catalog_command_service_client::ProductCatalogCommandServiceClient;
use super::proto::product_catalog_read_service_client::ProductCatalogReadServiceClient;
use super::{ProductCatalogGrpcAuthenticationError, ProductCatalogGrpcBearerToken};
use super::{proto, storefront_filters};
use super::{proto::StorefrontBatchError, storefront_batch, storefront_category};
use crate::{
    ProductResolvedAttributeFilter, ProductStorefrontAttributeFilterReadPort,
    ProductStorefrontAttributeFilterResolutionRequest,
};
use crate::{
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationItem,
    ProductStorefrontTagHydrationRequest, ProductStorefrontTagReadPort,
    StorefrontProductCardDetails, StorefrontProductCardDetailsRequest,
};
use prost::Message;

/// Consumer-side gRPC adapter implementing the Product-owned catalog read port.
pub struct GrpcProductCatalogReadProvider {
    client: ProductCatalogReadServiceClient<Channel>,
    authentication: Option<ProductCatalogGrpcBearerToken>,
    attached_values_authentication: Option<ProductCatalogGrpcBearerToken>,
    locale_replay_authentication: Option<ProductCatalogGrpcBearerToken>,
    variant_replay_authentication: Option<ProductCatalogGrpcBearerToken>,
}

impl GrpcProductCatalogReadProvider {
    pub fn from_channel(channel: Channel) -> Self {
        Self {
            client: ProductCatalogReadServiceClient::new(channel),
            authentication: None,
            attached_values_authentication: None,
            variant_replay_authentication: None,
            locale_replay_authentication: None,
        }
    }

    pub async fn connect(endpoint: Endpoint) -> Result<Self, tonic::transport::Error> {
        Ok(Self::from_channel(endpoint.connect().await?))
    }

    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls_config: ClientTlsConfig,
    ) -> Result<Self, tonic::transport::Error> {
        Ok(Self::from_channel(
            endpoint.tls_config(tls_config)?.connect().await?,
        ))
    }

    /// Installs a prevalidated deployment credential without exposing its secret value.
    pub fn with_authentication(mut self, authentication: ProductCatalogGrpcBearerToken) -> Self {
        self.authentication = Some(authentication);
        self
    }

    pub fn with_attached_values_authentication(
        mut self,
        authentication: ProductCatalogGrpcBearerToken,
    ) -> Self {
        self.attached_values_authentication = Some(authentication);
        self
    }

    pub fn with_variant_replay_authentication(
        mut self,
        authentication: ProductCatalogGrpcBearerToken,
    ) -> Self {
        self.variant_replay_authentication = Some(authentication);
        self
    }

    pub fn with_locale_replay_authentication(
        mut self,
        authentication: ProductCatalogGrpcBearerToken,
    ) -> Self {
        self.locale_replay_authentication = Some(authentication);
        self
    }

    /// Validates and installs the deployment bearer credential used for every RPC.
    pub fn with_bearer_token(
        self,
        secret: impl AsRef<str>,
    ) -> Result<Self, ProductCatalogGrpcAuthenticationError> {
        Ok(self.with_authentication(ProductCatalogGrpcBearerToken::new(secret)?))
    }

    fn read_request(
        &self,
        context: &PortContext,
        input: &impl Serialize,
    ) -> Result<Request<JsonRequest>, PortError> {
        let payload = JsonRequest {
            context_json: encode(context)?,
            input_json: encode(input)?,
        };
        grpc_request(payload, context, self.authentication.as_ref())
    }
}

#[async_trait]
impl crate::ProductStorefrontCategoryReadPort for GrpcProductCatalogReadProvider {
    async fn resolve_storefront_category_subtree(
        &self,
        mut context: PortContext,
        root: Uuid,
    ) -> Result<Vec<Uuid>, PortError> {
        storefront_batch::clamp_deadline(&mut context);
        context.require_read_semantics()?;
        storefront_category::root_id(root.as_bytes())?;
        let wire = super::proto::StorefrontCategorySubtreeRequest {
            tenant_id: context.tenant_id.clone(),
            correlation_id: context.correlation_id.clone(),
            locale: context.locale.clone(),
            traceparent: context.traceparent.clone(),
            causation_id: context.causation_id.clone(),
            deadline_ms: context.deadline_ms.unwrap_or_default(),
            root_category_id: root.as_bytes().to_vec(),
        };
        let response = self
            .client
            .clone()
            .resolve_storefront_category_subtree(grpc_request(
                wire,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(storefront_batch_status)?
            .into_inner();
        storefront_category::decode_subtree(root, response.category_ids)
    }
}

#[async_trait]
impl ProductStorefrontAttributeFilterReadPort for GrpcProductCatalogReadProvider {
    async fn resolve_storefront_attribute_filters(
        &self,
        mut context: PortContext,
        input: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError> {
        storefront_filters::validate_input(&input.filters)?;
        storefront_batch::clamp_deadline(&mut context);
        let wire_context =
            storefront_batch::request(&context, &[], Some(input.fallback_locale), None)?;
        let mut codes: Vec<&str> = Vec::new();
        for entry in &input.filters {
            if !codes
                .iter()
                .any(|code| code.eq_ignore_ascii_case(&entry.code))
            {
                codes.push(&entry.code);
            }
        }
        let wire = proto::StorefrontAttributeFiltersRequest {
            context: Some(wire_context),
            filters: input
                .filters
                .iter()
                .cloned()
                .map(|entry| proto::StorefrontAttributeSelection {
                    code: entry.code,
                    value: entry.value,
                })
                .collect(),
        };
        let response = self
            .client
            .clone()
            .resolve_storefront_attribute_filters(grpc_request(
                wire,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(storefront_batch_status)?
            .into_inner();
        if !response
            .filters
            .iter()
            .map(|entry| entry.code.as_str())
            .eq(codes)
        {
            return Err(storefront_filters::invalid_response());
        }
        let mut remaining = 1024;
        response
            .filters
            .into_iter()
            .map(|entry| {
                let expression = entry
                    .expression
                    .ok_or_else(storefront_filters::invalid_response)?;
                Ok(ProductResolvedAttributeFilter {
                    code: entry.code,
                    predicate: storefront_filters::decode_expression(
                        expression,
                        0,
                        &mut remaining,
                    )?,
                })
            })
            .collect()
    }
}

#[async_trait]
impl ProductStorefrontTagReadPort for GrpcProductCatalogReadProvider {
    async fn hydrate_storefront_product_tags(
        &self,
        mut context: PortContext,
        input: ProductStorefrontTagHydrationRequest,
    ) -> Result<ProductStorefrontTagHydration, PortError> {
        storefront_batch::clamp_deadline(&mut context);
        let wire = storefront_batch::request(
            &context,
            &input.product_ids,
            Some(input.fallback_locale),
            None,
        )?;
        let response = self
            .client
            .clone()
            .hydrate_storefront_tags(grpc_request(wire, &context, self.authentication.as_ref())?)
            .await
            .map_err(storefront_batch_status)?
            .into_inner();
        if !response
            .items
            .iter()
            .map(|item| item.product_id.as_slice())
            .eq(input.product_ids.iter().map(|id| id.as_bytes().as_slice()))
        {
            return Err(storefront_batch::invalid_response());
        }
        let items = input
            .product_ids
            .into_iter()
            .zip(response.items)
            .map(|(product_id, item)| ProductStorefrontTagHydrationItem {
                product_id,
                tags: item.tags,
            })
            .collect();
        Ok(ProductStorefrontTagHydration { items })
    }
}

#[async_trait]
impl ProductVariantReplayPort for GrpcProductCatalogReadProvider {
    async fn scan_variant_replay(
        &self,
        context: PortContext,
        input: ProductVariantReplayScan,
    ) -> Result<ProductVariantReplayPage, PortError> {
        let response = self
            .client
            .clone()
            .scan_variant_replay(replay_request(
                &context,
                &input,
                self.variant_replay_authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn load_variant_replay(
        &self,
        context: PortContext,
        variant_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductVariantReplayEntry>, PortError> {
        let response = self
            .client
            .clone()
            .load_variant_replay(replay_request(
                &context,
                &variant_ids,
                self.variant_replay_authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductLocaleReplayPort for GrpcProductCatalogReadProvider {
    async fn scan_locale_replay(
        &self,
        context: PortContext,
        input: ProductLocaleReplayScan,
    ) -> Result<ProductLocaleReplayPage, PortError> {
        let response = self
            .client
            .clone()
            .scan_locale_replay(replay_request(
                &context,
                &input,
                self.locale_replay_authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn load_locale_replay(
        &self,
        context: PortContext,
        keys: Vec<ProductLocaleReplayKey>,
    ) -> Result<Vec<ProductLocaleReplayEntry>, PortError> {
        let response = self
            .client
            .clone()
            .load_locale_replay(replay_request(
                &context,
                &keys,
                self.locale_replay_authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductAttachedValuesReadPort for GrpcProductCatalogReadProvider {
    async fn read_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        fallback_locale: &str,
    ) -> Result<Option<serde_json::Value>, PortError> {
        context.require_read_semantics()?;
        let authentication = self
            .attached_values_authentication
            .as_ref()
            .ok_or_else(|| {
                PortError::unavailable(
                    "product.attached_values_read_unavailable",
                    "Product attached values read is unavailable",
                )
            })?;
        let payload = JsonRequest {
            context_json: encode(&context)?,
            input_json: encode(&ReadAttachedValuesPayload {
                product_id,
                fallback_locale: fallback_locale.to_owned(),
            })?,
        };
        let response = self
            .client
            .clone()
            .read_attached_values(grpc_request(payload, &context, Some(authentication))?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductCatalogReadPort for GrpcProductCatalogReadProvider {
    async fn read_storefront_variant_product_projection(
        &self,
        context: PortContext,
        request: StorefrontVariantProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .read_storefront_variant_product_projection(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn read_product_projection(
        &self,
        context: PortContext,
        request: ProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        let payload = JsonRequest {
            context_json: encode(&context)?,
            input_json: encode(&request)?,
        };
        let response = self
            .client
            .clone()
            .read_product_projection(grpc_request(
                payload,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn read_variant_product_projection(
        &self,
        context: PortContext,
        request: VariantProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        let payload = JsonRequest {
            context_json: encode(&context)?,
            input_json: encode(&request)?,
        };
        let response = self
            .client
            .clone()
            .read_variant_product_projection(grpc_request(
                payload,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn list_published_products(
        &self,
        context: PortContext,
        request: PublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        let payload = JsonRequest {
            context_json: encode(&context)?,
            input_json: encode(&request)?,
        };
        let response = self
            .client
            .clone()
            .list_published_products(grpc_request(
                payload,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn load_storefront_product_card_details(
        &self,
        mut context: PortContext,
        input: StorefrontProductCardDetailsRequest,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError> {
        if let Some(channel) = &context.channel {
            if channel != &input.public_channel_slug {
                return Err(storefront_batch::invalid_batch());
            }
        } else {
            context.channel = Some(input.public_channel_slug);
        }
        storefront_batch::clamp_deadline(&mut context);
        let wire = storefront_batch::request(
            &context,
            &input.product_ids,
            input.fallback_locale,
            input.currency_code,
        )?;
        let result = self
            .client
            .clone()
            .load_storefront_card_details(grpc_request(
                wire,
                &context,
                self.authentication.as_ref(),
            )?)
            .await
            .map_err(storefront_batch_status)?
            .into_inner();
        let cards = result
            .cards
            .into_iter()
            .map(storefront_batch::card_from_wire)
            .collect::<Result<Vec<_>, _>>()?;
        if !cards
            .iter()
            .map(|card| card.product_id)
            .eq(input.product_ids)
        {
            return Err(storefront_batch::invalid_response());
        }
        Ok(cards)
    }

    async fn list_filtered_published_products(
        &self,
        context: PortContext,
        request: FilteredPublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        let expected_brand_id = request.brand_id;
        let expected_price_filter = request.query.price_filter.clone();
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .list_filtered_published_products(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        let page: StorefrontProductList = decode(&response.output_json)?;
        if page.applied_brand_id != expected_brand_id {
            return Err(PortError::unavailable(
                "product.brand_scope_unconfirmed",
                "Product did not confirm the requested brand scope",
            ));
        }
        if page.applied_price_filter != expected_price_filter {
            return Err(PortError::unavailable(
                "product.price_filter_unconfirmed",
                "Product did not confirm the requested price filter",
            ));
        }
        Ok(page)
    }

    async fn load_storefront_catalog_facets(
        &self,
        context: PortContext,
        request: StorefrontCatalogFacetsRequest,
    ) -> Result<Vec<StorefrontCatalogFacet>, PortError> {
        let expected_brand_id = request.brand_id;
        let expected_price_filter = request.query.price_filter.clone();
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .load_storefront_catalog_facets(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        let facets: Vec<StorefrontCatalogFacet> = decode(&response.output_json)?;
        if facets
            .iter()
            .any(|facet| facet.applied_brand_id != expected_brand_id)
        {
            return Err(PortError::unavailable(
                "product.brand_scope_unconfirmed",
                "Product did not confirm the requested brand scope",
            ));
        }
        if facets
            .iter()
            .any(|facet| facet.applied_price_filter != expected_price_filter)
        {
            return Err(PortError::unavailable(
                "product.price_filter_unconfirmed",
                "Product did not confirm the requested price filter",
            ));
        }
        Ok(facets)
    }

    async fn list_legacy_storefront_products(
        &self,
        context: PortContext,
        request: LegacyStorefrontProductsRequest,
    ) -> Result<LegacyStorefrontProductList, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .list_legacy_storefront_products(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn read_storefront_product_projection(
        &self,
        context: PortContext,
        request: StorefrontProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .read_storefront_product_projection(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductStorefrontHttpReadPort for GrpcProductCatalogReadProvider {
    async fn list_legacy_storefront_http_products(
        &self,
        context: PortContext,
        request: LegacyStorefrontHttpProductsRequest,
    ) -> Result<LegacyStorefrontProductList, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .list_legacy_storefront_http_products(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductVariantIdentityReadPort for GrpcProductCatalogReadProvider {
    async fn read_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentitiesRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .read_variant_identities(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn list_product_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentityListRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        let request = self.read_request(&context, &request)?;
        let response = self
            .client
            .clone()
            .list_product_variant_identities(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

/// Consumer-side gRPC adapter implementing the Product-owned catalog command port.
pub struct GrpcProductCatalogCommandProvider {
    client: ProductCatalogCommandServiceClient<Channel>,
    authentication: Option<ProductCatalogGrpcBearerToken>,
    attached_values_authentication: Option<ProductCatalogGrpcBearerToken>,
}

impl GrpcProductCatalogCommandProvider {
    pub fn from_channel(channel: Channel) -> Self {
        Self {
            client: ProductCatalogCommandServiceClient::new(channel),
            authentication: None,
            attached_values_authentication: None,
        }
    }

    pub async fn connect(endpoint: Endpoint) -> Result<Self, tonic::transport::Error> {
        Ok(Self::from_channel(endpoint.connect().await?))
    }

    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls_config: ClientTlsConfig,
    ) -> Result<Self, tonic::transport::Error> {
        Ok(Self::from_channel(
            endpoint.tls_config(tls_config)?.connect().await?,
        ))
    }

    pub fn with_authentication(mut self, authentication: ProductCatalogGrpcBearerToken) -> Self {
        self.authentication = Some(authentication);
        self
    }

    pub fn with_bearer_token(
        self,
        secret: impl AsRef<str>,
    ) -> Result<Self, ProductCatalogGrpcAuthenticationError> {
        Ok(self.with_authentication(ProductCatalogGrpcBearerToken::new(secret)?))
    }

    fn command_request(
        &self,
        context: &PortContext,
        input: &impl Serialize,
    ) -> Result<Request<JsonRequest>, PortError> {
        let payload = JsonRequest {
            context_json: encode(context)?,
            input_json: encode(input)?,
        };
        grpc_request(payload, context, self.authentication.as_ref())
    }

    pub fn with_attached_values_authentication(
        mut self,
        authentication: ProductCatalogGrpcBearerToken,
    ) -> Self {
        self.attached_values_authentication = Some(authentication);
        self
    }

    fn attached_values_request(
        &self,
        context: &PortContext,
        input: &impl Serialize,
    ) -> Result<Request<JsonRequest>, PortError> {
        context.require_write_semantics()?;
        let authentication = self
            .attached_values_authentication
            .as_ref()
            .ok_or_else(|| {
                PortError::unavailable(
                    "product.attached_values_write_unavailable",
                    "Product attached values write is unavailable",
                )
            })?;
        let payload = JsonRequest {
            context_json: encode(context)?,
            input_json: encode(input)?,
        };
        grpc_request(payload, context, Some(authentication))
    }
}

#[async_trait]
impl ProductAttachedValuesWritePort for GrpcProductCatalogCommandProvider {
    async fn update_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        values: Option<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>, PortError> {
        validate_attached_values_patch(values.as_ref())?;
        let request = self.attached_values_request(
            &context,
            &ProductInputPayload {
                product_id,
                input: values,
            },
        )?;
        let response = self
            .client
            .clone()
            .update_attached_values(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn delete_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<(), PortError> {
        let request = self.attached_values_request(&context, &ProductIdPayload { product_id })?;
        let response = self
            .client
            .clone()
            .delete_attached_values(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }
}

#[async_trait]
impl ProductCatalogCommandPort for GrpcProductCatalogCommandProvider {
    async fn create_product(
        &self,
        context: PortContext,
        input: CreateProductInput,
    ) -> Result<ProductResponse, PortError> {
        let request = self.command_request(&context, &input)?;
        let response = self
            .client
            .clone()
            .create_product(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn preview_variant_axes(
        &self,
        context: PortContext,
        product_id: Uuid,
        input: SetVariantAxesInput,
    ) -> Result<VariantAxesPreviewResponse, PortError> {
        let payload = ProductInputPayload { product_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .preview_variant_axes(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn set_variant_axes(
        &self,
        context: PortContext,
        product_id: Uuid,
        input: SetVariantAxesInput,
    ) -> Result<Vec<VariantAxisConfigResponse>, PortError> {
        let payload = ProductInputPayload { product_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .set_variant_axes(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn update_product(
        &self,
        context: PortContext,
        product_id: Uuid,
        input: UpdateProductInput,
    ) -> Result<ProductResponse, PortError> {
        let payload = ProductInputPayload { product_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .update_product(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn delete_product(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<(), PortError> {
        let payload = ProductIdPayload { product_id };
        let request = self.command_request(&context, &payload)?;
        let _ = self
            .client
            .clone()
            .delete_product(request)
            .await
            .map_err(status_to_port_error)?;
        Ok(())
    }

    async fn publish_product(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        let payload = ProductIdPayload { product_id };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .publish_product(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn unpublish_product(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        let payload = ProductIdPayload { product_id };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .unpublish_product(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn archive_product(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        let payload = ProductIdPayload { product_id };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .archive_product(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn create_variant(
        &self,
        context: PortContext,
        product_id: Uuid,
        input: CreateVariantInput,
    ) -> Result<VariantResponse, PortError> {
        let payload = ProductInputPayload { product_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .create_variant(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn update_variant(
        &self,
        context: PortContext,
        variant_id: Uuid,
        input: UpdateVariantInput,
    ) -> Result<VariantResponse, PortError> {
        let payload = VariantInputPayload { variant_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .update_variant_with_revision(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn delete_variant(
        &self,
        context: PortContext,
        variant_id: Uuid,
        expected_revision: String,
    ) -> Result<(), PortError> {
        let payload = DeleteVariantPayload {
            variant_id,
            expected_revision,
        };
        let request = self.command_request(&context, &payload)?;
        let _ = self
            .client
            .clone()
            .delete_variant_with_revision(request)
            .await
            .map_err(status_to_port_error)?;
        Ok(())
    }

    async fn add_product_image(
        &self,
        context: PortContext,
        product_id: Uuid,
        input: AddProductImageInput,
    ) -> Result<ProductImageResponse, PortError> {
        let payload = ProductInputPayload { product_id, input };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .add_product_image(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn update_product_image(
        &self,
        context: PortContext,
        product_id: Uuid,
        image_id: Uuid,
        input: UpdateProductImageInput,
    ) -> Result<ProductImageResponse, PortError> {
        let payload = UpdateProductImagePayload {
            product_id,
            image_id,
            input,
        };
        let request = self.command_request(&context, &payload)?;
        let response = self
            .client
            .clone()
            .update_product_image(request)
            .await
            .map_err(status_to_port_error)?
            .into_inner();
        decode(&response.output_json)
    }

    async fn delete_product_image(
        &self,
        context: PortContext,
        product_id: Uuid,
        image_id: Uuid,
    ) -> Result<(), PortError> {
        let payload = ProductImageIdPayload {
            product_id,
            image_id,
        };
        let request = self.command_request(&context, &payload)?;
        let _ = self
            .client
            .clone()
            .delete_product_image(request)
            .await
            .map_err(status_to_port_error)?;
        Ok(())
    }

    async fn reorder_product_images(
        &self,
        context: PortContext,
        product_id: Uuid,
        image_ids: Vec<Uuid>,
    ) -> Result<(), PortError> {
        let payload = ReorderProductImagesPayload {
            product_id,
            image_ids,
        };
        let request = self.command_request(&context, &payload)?;
        let _ = self
            .client
            .clone()
            .reorder_product_images(request)
            .await
            .map_err(status_to_port_error)?;
        Ok(())
    }
}

fn replay_request(
    context: &PortContext,
    input: &impl Serialize,
    credential: Option<&ProductCatalogGrpcBearerToken>,
) -> Result<Request<JsonRequest>, PortError> {
    context.require_read_semantics()?;
    let credential = credential.ok_or_else(|| {
        PortError::forbidden(
            "product.replay_credential_missing",
            "Product replay requires its dedicated credential",
        )
    })?;
    let input = JsonRequest {
        context_json: encode(context)?,
        input_json: encode(input)?,
    };
    grpc_request(input, context, Some(credential))
}

fn grpc_request<T>(
    payload: T,
    context: &PortContext,
    authentication: Option<&ProductCatalogGrpcBearerToken>,
) -> Result<Request<T>, PortError> {
    let mut request = Request::new(payload);
    if let Some(deadline_ms) = context.deadline_ms.filter(|deadline| *deadline > 0) {
        request.set_timeout(Duration::from_millis(deadline_ms));
    }

    let Some(authentication) = authentication else {
        return Ok(request);
    };
    if context.tenant_id != context.tenant_id.trim()
        || Uuid::parse_str(context.tenant_id.as_str()).is_err()
    {
        return Err(PortError::validation(
            "product.grpc_tenant_id_invalid",
            "Product gRPC tenant context is invalid",
        ));
    }
    let tenant_id = MetadataValue::<Ascii>::try_from(context.tenant_id.as_str()).map_err(|_| {
        PortError::validation(
            "product.grpc_tenant_id_invalid",
            "Product gRPC tenant context is invalid",
        )
    })?;
    request
        .metadata_mut()
        .insert(AUTHORIZATION_METADATA, authentication.authorization_value());
    request.metadata_mut().insert(TENANT_ID_METADATA, tenant_id);
    Ok(request)
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, PortError> {
    serde_json::to_vec(value).map_err(|error| {
        PortError::invariant_violation("product.transport_encode", error.to_string())
    })
}

fn decode<T: DeserializeOwned>(value: &[u8]) -> Result<T, PortError> {
    serde_json::from_slice(value).map_err(|error| {
        PortError::invariant_violation("product.transport_decode", error.to_string())
    })
}

fn status_to_port_error(status: Status) -> PortError {
    if !status.details().is_empty()
        && let Ok(error) = serde_json::from_slice::<PortError>(status.details())
    {
        return error;
    }

    plain_status_to_port_error(status)
}

fn storefront_batch_status(status: Status) -> PortError {
    let details = StorefrontBatchError::decode(status.details()).ok();
    let mut error = plain_status_to_port_error(status);
    if let Some(details) = details
        .filter(|details| details.code.starts_with("product.") || details.code.starts_with("port."))
    {
        error.code = details.code;
        error.retryable = details.retryable;
    }
    error
}

fn plain_status_to_port_error(status: Status) -> PortError {
    if status.code() == Code::Unimplemented {
        return PortError::new(
            PortErrorKind::Unavailable,
            "product.grpc_operation_unsupported",
            "The configured Product provider does not support this operation",
            false,
        );
    }

    let kind = match status.code() {
        Code::InvalidArgument => PortErrorKind::Validation,
        Code::NotFound => PortErrorKind::NotFound,
        Code::AlreadyExists | Code::Aborted | Code::FailedPrecondition => PortErrorKind::Conflict,
        Code::PermissionDenied | Code::Unauthenticated => PortErrorKind::Forbidden,
        // Tonic also converts an expired transport deadline to Cancelled.
        Code::Cancelled | Code::DeadlineExceeded => PortErrorKind::Timeout,
        Code::Unavailable | Code::ResourceExhausted => PortErrorKind::Unavailable,
        _ => PortErrorKind::InvariantViolation,
    };
    let retryable = matches!(kind, PortErrorKind::Timeout | PortErrorKind::Unavailable);
    PortError::new(
        kind,
        format!(
            "product.grpc.{}",
            status.code().description().replace(' ', "_")
        ),
        status.message(),
        retryable,
    )
}

#[cfg(test)]
mod tests {
    use rustok_api::{PortActor, PortErrorKind};

    use super::*;

    #[test]
    fn structured_port_error_is_preserved_from_grpc_status_details() {
        let expected = PortError::validation("product.sku_invalid", "SKU format is invalid");
        let encoded = serde_json::to_vec(&expected).expect("port error should serialize");
        let status =
            Status::with_details(Code::InvalidArgument, "validation failed", encoded.into());

        assert_eq!(status_to_port_error(status), expected);
    }

    #[test]
    fn unsupported_rpc_is_unavailable_without_retry() {
        let error = status_to_port_error(Status::unimplemented("method not available"));
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "product.grpc_operation_unsupported");
        assert!(!error.retryable);
    }

    #[test]
    fn unstructured_transport_status_retains_retryability() {
        let error = status_to_port_error(Status::unavailable("down"));
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert!(error.retryable);
    }

    #[test]
    fn transport_deadline_statuses_are_retryable_timeouts() {
        for status in [
            Status::cancelled("Timeout expired"),
            Status::deadline_exceeded("Product deadline exceeded"),
        ] {
            let error = status_to_port_error(status);
            assert_eq!(error.kind, PortErrorKind::Timeout);
            assert!(error.retryable);
        }
    }

    #[test]
    fn authenticated_request_carries_bearer_and_tenant_metadata() {
        let tenant_id = Uuid::new_v4().to_string();
        let context = PortContext::new(
            tenant_id.clone(),
            PortActor::service("rustok-server"),
            "en",
            "corr-auth",
        );
        let authentication = ProductCatalogGrpcBearerToken::new("catalog-secret")
            .expect("valid bearer token should be accepted");
        let request = grpc_request((), &context, Some(&authentication))
            .expect("authenticated request should be created");

        assert_eq!(
            request
                .metadata()
                .get(AUTHORIZATION_METADATA)
                .and_then(|value| value.to_str().ok()),
            Some("Bearer catalog-secret")
        );
        assert_eq!(
            request
                .metadata()
                .get(TENANT_ID_METADATA)
                .and_then(|value| value.to_str().ok()),
            Some(tenant_id.as_str())
        );
    }

    #[test]
    fn authenticated_request_rejects_invalid_tenant_metadata() {
        let context = PortContext::new(
            "tenant-not-a-uuid",
            PortActor::service("rustok-server"),
            "en",
            "corr-invalid-tenant",
        );
        let authentication = ProductCatalogGrpcBearerToken::new("catalog-secret")
            .expect("valid bearer token should be accepted");
        let error = grpc_request((), &context, Some(&authentication))
            .expect_err("invalid Product tenant must fail before transport");
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "product.grpc_tenant_id_invalid");
    }
}
