use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_product::{
    ProductCatalogCommandPort, ProductCatalogReadPort, ProductCatalogReadRuntime,
    ProductFulfillmentRequirement, ProductProjectionRequest, ProductStatus,
    ProductVariantIdentitiesRequest, ProductVariantIdentityListRequest,
    ProductVariantIdentityReadPort, ProductVariantIdentitySnapshot, PublishedProductsRequest,
    StorefrontProductList, StorefrontProductListItem, StorefrontVariantProductProjectionRequest,
    VariantProductProjectionRequest,
    dto::{
        AddProductImageInput, CreateProductInput, CreateVariantInput, ProductImageResponse,
        ProductResponse, SetVariantAxesInput, UpdateProductImageInput, UpdateProductInput,
        UpdateVariantInput, VariantAxesPreviewResponse, VariantAxisConfigResponse, VariantResponse,
    },
};
use rustok_product_ports::grpc::{
    GrpcProductCatalogCommandProvider, GrpcProductCatalogReadProvider,
    ProductCatalogCommandGrpcService, ProductCatalogGrpcBearerAuthenticator,
    ProductCatalogGrpcBearerInterceptor, ProductCatalogGrpcBearerToken,
    ProductCatalogGrpcOperation, ProductCatalogGrpcService,
    proto::product_catalog_command_service_server::ProductCatalogCommandServiceServer,
    proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
};
use rustok_product_ports::{ProductAttachedValuesReadPort, ProductAttachedValuesWritePort};
use rustok_product_ports::{
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationItem,
    ProductStorefrontTagHydrationRequest, ProductStorefrontTagReadPort,
    StorefrontProductCardDetails, StorefrontProductCardDetailsRequest, StorefrontProductListImage,
    StorefrontProductListPrice,
};
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Endpoint, Server};
use uuid::Uuid;

struct MockProductCatalogReadPort {
    tenant_id: Uuid,
    product_id: Uuid,
    variant_id: Uuid,
}

impl MockProductCatalogReadPort {
    fn validate_context(&self, context: &PortContext) -> Result<(), PortError> {
        context.require_policy(PortCallPolicy::read())?;
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert_eq!(
            context.actor,
            PortActor::service("trusted-product-catalog-conformance")
        );
        assert_eq!(context.channel.as_deref(), Some("web"));
        Ok(())
    }

    fn product(&self) -> ProductResponse {
        let now = Utc::now();
        ProductResponse {
            id: self.product_id,
            tenant_id: self.tenant_id,
            status: ProductStatus::Active,
            seller_id: None,
            vendor: Some("RusToK".to_string()),
            product_type: Some("demo".to_string()),
            fulfillment_requirement: ProductFulfillmentRequirement::Physical,
            shipping_profile_slug: Some("default".to_string()),
            primary_category_id: None,
            tags: vec!["remote".to_string()],
            brands: Vec::new(),
            metadata: serde_json::json!({"transport": "grpc"}),
            created_at: now,
            updated_at: now,
            published_at: Some(now),
            revision: 1,
            translations: Vec::new(),
            variant_axes: Vec::new(),
            variants: Vec::new(),
            images: Vec::new(),
            storefront_attributes: Vec::new(),
            storefront_catalog_tags: Vec::new(),
        }
    }
}

#[async_trait]
impl ProductAttachedValuesReadPort for MockProductCatalogReadPort {
    async fn read_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        fallback_locale: &str,
    ) -> Result<Option<serde_json::Value>, PortError> {
        context.require_read_semantics()?;
        assert_eq!(
            context.actor,
            PortActor::service("trusted-product-attached-values")
        );
        assert_eq!(context.locale, "en");
        assert_eq!(fallback_locale, "ru");
        if context.tenant_id != self.tenant_id.to_string() || product_id != self.product_id {
            return Err(PortError::not_found(
                "product.not_found",
                "Product not found",
            ));
        }
        Ok(Some(serde_json::json!({"tagline": "localized detail"})))
    }
}

#[async_trait]
impl ProductStorefrontTagReadPort for MockProductCatalogReadPort {
    async fn hydrate_storefront_product_tags(
        &self,
        context: PortContext,
        input: ProductStorefrontTagHydrationRequest,
    ) -> Result<ProductStorefrontTagHydration, PortError> {
        self.validate_context(&context)?;
        assert_eq!(input.fallback_locale, "en-GB");
        assert_eq!(input.product_ids, [self.product_id]);
        Ok(ProductStorefrontTagHydration {
            items: vec![ProductStorefrontTagHydrationItem {
                product_id: self.product_id,
                tags: vec!["remote".into()],
            }],
        })
    }
}

#[async_trait]
impl ProductCatalogReadPort for MockProductCatalogReadPort {
    async fn load_storefront_product_card_details(
        &self,
        context: PortContext,
        input: StorefrontProductCardDetailsRequest,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError> {
        self.validate_context(&context)?;
        assert_eq!(input.public_channel_slug, "web");
        assert_eq!(input.currency_code.as_deref(), Some("USD"));
        assert_eq!(input.product_ids, [self.product_id]);
        Ok(vec![StorefrontProductCardDetails {
            product_id: self.product_id,
            primary_image: Some(StorefrontProductListImage {
                media_id: self.variant_id,
                url: "/fixture-image".into(),
                alt_text: Some("Owner photo".into()),
                position: 2,
            }),
            price_from: Some(StorefrontProductListPrice {
                currency_code: "USD".into(),
                amount: rust_decimal::Decimal::from_str_exact("90071992547409.12345").unwrap(),
                compare_at_amount: Some(
                    rust_decimal::Decimal::from_str_exact("90071992547410.12345").unwrap(),
                ),
                on_sale: true,
            }),
        }])
    }

    async fn read_storefront_product_projection(
        &self,
        context: PortContext,
        request: rustok_product::StorefrontProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        self.validate_context(&context)?;
        match request.subject {
            rustok_product::StorefrontProductProjectionSubject::ProductId { product_id }
                if product_id != self.product_id =>
            {
                return Ok(None);
            }
            _ => {}
        }
        let mut product = self.product();
        product.variants.push(VariantResponse {
            id: self.variant_id,
            revision: "1".into(),
            product_id: self.product_id,
            image_id: None,
            sku: Some("test-sku".into()),
            barcode: None,
            shipping_profile_slug: None,
            title: "Test SKU".into(),
            translations: Vec::new(),
            combination_identity: None,
            axis_values: Vec::new(),
            prices: Vec::new(),
            inventory_quantity: 0,
            inventory_policy: "deny".into(),
            in_stock: false,
            weight: None,
            weight_unit: None,
            position: 0,
        });
        Ok(Some(product))
    }

    async fn read_storefront_variant_product_projection(
        &self,
        context: PortContext,
        request: StorefrontVariantProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        self.validate_context(&context)?;
        assert_eq!(request.locale.as_deref(), Some("en"));
        assert_eq!(request.fallback_locale.as_deref(), Some("en-GB"));
        assert_eq!(request.public_channel_slug.as_deref(), Some("web"));
        Ok((request.variant_id == self.variant_id).then(|| self.product()))
    }

    async fn read_product_projection(
        &self,
        context: PortContext,
        request: ProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        self.validate_context(&context)?;
        if request.product_id != self.product_id {
            return Err(PortError::not_found(
                "product.product_not_found",
                "product was not found",
            ));
        }
        Ok(self.product())
    }

    async fn read_variant_product_projection(
        &self,
        context: PortContext,
        request: VariantProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        self.validate_context(&context)?;
        if request.variant_id != self.variant_id {
            return Err(PortError::not_found(
                "product.variant_not_found",
                "product variant was not found",
            ));
        }
        Ok(self.product())
    }

    async fn list_published_products(
        &self,
        context: PortContext,
        request: PublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        self.validate_context(&context)?;
        assert_eq!(request.public_channel_slug.as_deref(), Some("web"));
        let product = self.product();
        Ok(StorefrontProductList {
            applied_brand_id: None,
            applied_tag_id: None,
            applied_price_filter: None,
            price_filter_available: None,
            items: vec![StorefrontProductListItem {
                id: product.id,
                status: product.status,
                title: "Remote product".to_string(),
                handle: "remote-product".to_string(),
                seller_id: product.seller_id,
                vendor: product.vendor,
                product_type: product.product_type,
                tags: product.tags,
                primary_image: None,
                price_from: None,
                created_at: product.created_at,
                published_at: product.published_at,
            }],
            total: 1,
            page: request.page,
            per_page: request.per_page,
            has_next: false,
        })
    }
}

#[async_trait]
impl ProductVariantIdentityReadPort for MockProductCatalogReadPort {
    async fn read_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentitiesRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        self.validate_context(&context)?;
        if request.variant_ids != [self.variant_id] {
            return Err(PortError::not_found(
                "product.variant_identity_missing",
                "one or more SKUs were not found in the current tenant",
            ));
        }
        assert_eq!(request.product_id, Some(self.product_id));
        Ok(vec![self.identity()])
    }

    async fn list_product_variant_identities(
        &self,
        context: PortContext,
        request: ProductVariantIdentityListRequest,
    ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
        self.validate_context(&context)?;
        assert_eq!(request.product_ids, [self.product_id]);
        Ok(vec![self.identity()])
    }
}

impl MockProductCatalogReadPort {
    fn identity(&self) -> ProductVariantIdentitySnapshot {
        ProductVariantIdentitySnapshot {
            tenant_id: self.tenant_id,
            product_id: self.product_id,
            variant_id: self.variant_id,
        }
    }
}

fn read_context(tenant_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("untrusted-product-client"),
        "en",
        Uuid::new_v4().to_string(),
    )
    .with_channel("web")
    .with_deadline(Duration::from_secs(5))
}

#[tokio::test]
async fn loopback_grpc_provider_executes_the_product_catalog_port_contract() {
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    let variant_id = Uuid::new_v4();
    let provider = Arc::new(MockProductCatalogReadPort {
        tenant_id,
        product_id,
        variant_id,
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback listener should bind");
    let address = listener
        .local_addr()
        .expect("loopback listener address should exist");
    let incoming = TcpListenerStream::new(listener);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let authentication = ProductCatalogGrpcBearerAuthenticator::new(
        "loopback-catalog-token",
        PortActor::service("trusted-product-catalog-conformance"),
    )
    .expect("test credential must be valid")
    .with_allowed_operations([
        ProductCatalogGrpcOperation::ReadProductProjection,
        ProductCatalogGrpcOperation::ReadVariantProductProjection,
        ProductCatalogGrpcOperation::ListPublishedProducts,
        ProductCatalogGrpcOperation::ReadVariantIdentities,
        ProductCatalogGrpcOperation::ListProductVariantIdentities,
        ProductCatalogGrpcOperation::ReadStorefrontVariantProductProjection,
        ProductCatalogGrpcOperation::LoadStorefrontCardDetails,
        ProductCatalogGrpcOperation::HydrateStorefrontTags,
    ]);
    let expected_identity = provider.identity();
    let attached_token =
        ProductCatalogGrpcBearerToken::new("loopback-attached-read-token").unwrap();
    let attached_authentication = ProductCatalogGrpcBearerAuthenticator::from_token(
        attached_token.clone(),
        PortActor::service("trusted-product-attached-values"),
    )
    .with_allowed_operations([ProductCatalogGrpcOperation::ReadAttachedValues]);
    let server_service = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(provider.clone())
            .with_variant_identity_read_port(provider.clone())
            .with_storefront_tag_read_port(provider.clone())
            .with_attached_values_read_port(provider),
        ProductCatalogGrpcBearerInterceptor::new(authentication)
            .with_additional_authenticator(attached_authentication),
    );
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(server_service)
            .serve_with_incoming_shutdown(incoming, async {
                drop(shutdown_rx.await);
            })
            .await
            .expect("loopback Product gRPC server should run");
    });
    let remote = GrpcProductCatalogReadProvider::connect(
        Endpoint::from_shared(format!("http://{address}"))
            .expect("loopback endpoint should parse")
            .connect_timeout(Duration::from_secs(5)),
    )
    .await
    .expect("loopback Product gRPC client should connect");

    let identity_request = ProductVariantIdentitiesRequest {
        product_id: Some(product_id),
        variant_ids: vec![variant_id],
    };
    let unauthenticated = remote
        .read_variant_identities(read_context(tenant_id), identity_request.clone())
        .await
        .expect_err("SKU identity calls require a bearer credential");
    assert_eq!(unauthenticated.kind, PortErrorKind::Forbidden);
    assert!(!unauthenticated.retryable);

    let tag_request = ProductStorefrontTagHydrationRequest {
        product_ids: vec![product_id],
        fallback_locale: "en-GB".into(),
    };
    let unauthenticated_tags = remote
        .hydrate_storefront_product_tags(read_context(tenant_id), tag_request.clone())
        .await
        .expect_err("post-page tags still require the authenticated Product boundary");
    assert_eq!(unauthenticated_tags.kind, PortErrorKind::Forbidden);

    let missing = remote
        .read_attached_values(read_context(tenant_id), product_id, "ru")
        .await
        .expect_err("attached values require their own credential");
    assert_eq!(missing.code, "product.attached_values_read_unavailable");
    let remote = remote.with_attached_values_authentication(
        ProductCatalogGrpcBearerToken::new("loopback-catalog-token").unwrap(),
    );
    let forbidden = remote
        .read_attached_values(read_context(tenant_id), product_id, "ru")
        .await
        .expect_err("catalog read authority may not load attached values");
    assert_eq!(forbidden.kind, PortErrorKind::Forbidden);
    let remote = remote.with_authentication(attached_token.clone());
    let forbidden = remote
        .read_variant_identities(read_context(tenant_id), identity_request.clone())
        .await
        .expect_err("attached values authority may not query SKU identities");
    assert_eq!(forbidden.kind, PortErrorKind::Forbidden);
    let forbidden_tags = remote
        .hydrate_storefront_product_tags(read_context(tenant_id), tag_request.clone())
        .await
        .expect_err("attached-value authority must not grant post-page tags");
    assert_eq!(forbidden_tags.kind, PortErrorKind::Forbidden);

    let remote = Arc::new(
        remote
            .with_bearer_token("loopback-catalog-token")
            .expect("test credential must be valid")
            .with_attached_values_authentication(attached_token),
    );
    let request = StorefrontProductCardDetailsRequest {
        product_ids: vec![product_id],
        fallback_locale: Some("en-GB".into()),
        public_channel_slug: "web".into(),
        currency_code: Some("USD".into()),
    };
    let card = remote
        .load_storefront_product_card_details(read_context(tenant_id), request.clone())
        .await
        .expect("typed gRPC details are available")
        .remove(0);
    assert_eq!(card.product_id, product_id);
    assert_eq!(
        card.primary_image.unwrap().alt_text.as_deref(),
        Some("Owner photo")
    );
    let price = card.price_from.unwrap();
    assert_eq!(price.amount.to_string(), "90071992547409.12345");
    assert_eq!(
        price.compare_at_amount.unwrap().to_string(),
        "90071992547410.12345"
    );
    let tags = remote
        .hydrate_storefront_product_tags(
            read_context(tenant_id),
            ProductStorefrontTagHydrationRequest {
                product_ids: vec![product_id],
                fallback_locale: "en-GB".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(tags.items[0].tags, ["remote"]);
    let duplicate = StorefrontProductCardDetailsRequest {
        product_ids: vec![product_id, product_id],
        ..request
    };
    assert_eq!(
        remote
            .load_storefront_product_card_details(read_context(tenant_id), duplicate)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );

    let runtime = ProductCatalogReadRuntime::external(remote.clone())
        .with_variant_identity_read_port(remote.clone())
        .with_attached_values_read_port(remote.clone());
    let attached = runtime
        .attached_values_read_port()
        .expect("selected gRPC attached values port");
    assert_eq!(
        attached
            .read_attached_values(read_context(tenant_id), product_id, "ru")
            .await
            .unwrap(),
        Some(serde_json::json!({"tagline": "localized detail"})),
    );
    let foreign_tenant = attached
        .read_attached_values(read_context(Uuid::new_v4()), product_id, "ru")
        .await
        .expect_err("foreign tenant must not see attached values");
    assert_eq!(foreign_tenant.kind, PortErrorKind::NotFound);
    let identity_port = runtime
        .variant_identity_read_port()
        .expect("the selected remote runtime must provide SKU identities");
    let identities = identity_port
        .read_variant_identities(read_context(tenant_id), identity_request)
        .await
        .expect("SKU identity lookup should cross gRPC");
    assert_eq!(
        identities.as_slice(),
        std::slice::from_ref(&expected_identity)
    );

    let listed = identity_port
        .list_product_variant_identities(
            read_context(tenant_id),
            ProductVariantIdentityListRequest {
                product_ids: vec![product_id],
            },
        )
        .await
        .expect("SKU identities for the selected Product page should cross gRPC");
    assert_eq!(listed, [expected_identity]);

    let missing_identity = identity_port
        .read_variant_identities(
            read_context(tenant_id),
            ProductVariantIdentitiesRequest {
                product_id: Some(product_id),
                variant_ids: vec![Uuid::new_v4()],
            },
        )
        .await
        .expect_err("missing SKU must retain its typed owner error");
    assert_eq!(missing_identity.kind, PortErrorKind::NotFound);
    assert_eq!(missing_identity.code, "product.variant_identity_missing");
    assert!(!missing_identity.retryable);

    let product = remote
        .read_product_projection(
            read_context(tenant_id),
            ProductProjectionRequest {
                product_id,
                locale: Some("en".to_string()),
                fallback_locale: None,
            },
        )
        .await
        .expect("product projection should cross gRPC");
    assert_eq!(product.id, product_id);
    assert_eq!(product.tenant_id, tenant_id);

    let variant_product = remote
        .read_variant_product_projection(
            read_context(tenant_id),
            VariantProductProjectionRequest {
                variant_id,
                locale: Some("en".to_string()),
                fallback_locale: None,
            },
        )
        .await
        .expect("variant-first projection should cross gRPC");
    assert_eq!(variant_product.id, product_id);

    let storefront_request = StorefrontVariantProductProjectionRequest {
        variant_id,
        locale: Some("en".to_string()),
        fallback_locale: Some("en-GB".to_string()),
        public_channel_slug: Some("web".to_string()),
    };
    let storefront_product = runtime
        .read_port()
        .read_storefront_variant_product_projection(
            read_context(tenant_id),
            storefront_request.clone(),
        )
        .await
        .expect("storefront SKU projection should cross gRPC")
        .expect("published SKU should resolve");
    assert_eq!(storefront_product.id, product_id);
    assert_eq!(storefront_product.tenant_id, tenant_id);
    let hidden = runtime
        .read_port()
        .read_storefront_variant_product_projection(
            read_context(tenant_id),
            StorefrontVariantProductProjectionRequest {
                variant_id: Uuid::new_v4(),
                ..storefront_request
            },
        )
        .await
        .expect("owner absence should cross gRPC");
    assert!(hidden.is_none());

    let page = remote
        .list_published_products(
            read_context(tenant_id),
            PublishedProductsRequest {
                locale: Some("en".to_string()),
                fallback_locale: None,
                public_channel_slug: Some("web".to_string()),
                page: 1,
                per_page: 24,
            },
        )
        .await
        .expect("published products should cross gRPC");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, product_id);

    let missing = remote
        .read_product_projection(
            read_context(tenant_id),
            ProductProjectionRequest {
                product_id: Uuid::new_v4(),
                locale: None,
                fallback_locale: None,
            },
        )
        .await
        .expect_err("typed owner errors should cross gRPC details");
    assert_eq!(missing.kind, PortErrorKind::NotFound);
    assert_eq!(missing.code, "product.product_not_found");

    let missing_deadline = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("untrusted-product-client"),
        "en",
        Uuid::new_v4().to_string(),
    )
    .with_channel("web");
    let deadline_error = remote
        .list_published_products(
            missing_deadline,
            PublishedProductsRequest {
                locale: None,
                fallback_locale: None,
                public_channel_slug: Some("web".to_string()),
                page: 1,
                per_page: 24,
            },
        )
        .await
        .expect_err("deadline policy should cross gRPC details");
    assert_eq!(deadline_error.kind, PortErrorKind::Timeout);
    assert_eq!(deadline_error.code, "port.deadline_required");

    if shutdown_tx.send(()).is_err() {
        // Server task already stopped before explicit shutdown.
    }
    server
        .await
        .expect("loopback Product gRPC server task should stop");
}

struct MockProductCatalogCommandPort {
    tenant_id: Uuid,
    product_id: Uuid,
}

#[async_trait]
impl ProductCatalogCommandPort for MockProductCatalogCommandPort {
    async fn create_product(
        &self,
        context: PortContext,
        input: CreateProductInput,
    ) -> Result<ProductResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert_eq!(
            context.actor,
            PortActor::service("trusted-product-catalog-conformance")
        );
        let now = Utc::now();
        Ok(ProductResponse {
            id: self.product_id,
            tenant_id: self.tenant_id,
            status: if input.publish {
                ProductStatus::Active
            } else {
                ProductStatus::Draft
            },
            seller_id: None,
            vendor: Some("RusToK".to_string()),
            product_type: Some("demo".to_string()),
            fulfillment_requirement: ProductFulfillmentRequirement::Physical,
            shipping_profile_slug: Some("default".to_string()),
            primary_category_id: None,
            tags: vec!["created-via-grpc".to_string()],
            brands: Vec::new(),
            metadata: serde_json::json!({"created_via": "grpc"}),
            created_at: now,
            updated_at: now,
            published_at: if input.publish { Some(now) } else { None },
            revision: 1,
            translations: Vec::new(),
            variant_axes: Vec::new(),
            variants: Vec::new(),
            images: Vec::new(),
            storefront_attributes: Vec::new(),
            storefront_catalog_tags: Vec::new(),
        })
    }

    async fn preview_variant_axes(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _input: SetVariantAxesInput,
    ) -> Result<VariantAxesPreviewResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn set_variant_axes(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _input: SetVariantAxesInput,
    ) -> Result<Vec<VariantAxisConfigResponse>, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn update_product(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _input: UpdateProductInput,
    ) -> Result<ProductResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn delete_product(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<(), PortError> {
        context.require_policy(PortCallPolicy::write())?;
        assert_eq!(product_id, self.product_id);
        Ok(())
    }

    async fn publish_product(
        &self,
        _context: PortContext,
        _product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn unpublish_product(
        &self,
        _context: PortContext,
        _product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn archive_product(
        &self,
        _context: PortContext,
        _product_id: Uuid,
    ) -> Result<ProductResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn create_variant(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _input: CreateVariantInput,
    ) -> Result<VariantResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn update_variant(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        _input: UpdateVariantInput,
    ) -> Result<VariantResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn delete_variant(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        expected_revision: String,
    ) -> Result<(), PortError> {
        if expected_revision == "23" {
            Ok(())
        } else {
            Err(PortError::conflict(
                "product.variant_revision_conflict",
                "The variant revision changed",
            ))
        }
    }

    async fn add_product_image(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _input: AddProductImageInput,
    ) -> Result<ProductImageResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn update_product_image(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _image_id: Uuid,
        _input: UpdateProductImageInput,
    ) -> Result<ProductImageResponse, PortError> {
        Err(PortError::unavailable(
            "mock.unimplemented",
            "not used in test",
        ))
    }

    async fn delete_product_image(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _image_id: Uuid,
    ) -> Result<(), PortError> {
        Ok(())
    }

    async fn reorder_product_images(
        &self,
        _context: PortContext,
        _product_id: Uuid,
        _image_ids: Vec<Uuid>,
    ) -> Result<(), PortError> {
        Ok(())
    }
}

#[tokio::test]
async fn loopback_grpc_provider_executes_the_product_catalog_command_port_contract() {
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();

    let provider = Arc::new(MockProductCatalogCommandPort {
        tenant_id,
        product_id,
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback listener should bind");
    let address = listener
        .local_addr()
        .expect("loopback listener address should exist");
    let incoming = TcpListenerStream::new(listener);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let authentication = ProductCatalogGrpcBearerAuthenticator::new(
        "loopback-command-token",
        PortActor::service("trusted-product-catalog-conformance"),
    )
    .expect("test credential must be valid")
    .with_allowed_operations([
        ProductCatalogGrpcOperation::CreateProduct,
        ProductCatalogGrpcOperation::DeleteProduct,
        ProductCatalogGrpcOperation::DeleteVariant,
    ]);
    let attached_token =
        ProductCatalogGrpcBearerToken::new("loopback-attached-write-token").unwrap();
    let attached_authentication = ProductCatalogGrpcBearerAuthenticator::from_token(
        attached_token.clone(),
        PortActor::service("trusted-product-attached-values"),
    )
    .with_allowed_operations([
        ProductCatalogGrpcOperation::UpdateAttachedValues,
        ProductCatalogGrpcOperation::DeleteAttachedValues,
    ]);

    let server_service = ProductCatalogCommandServiceServer::with_interceptor(
        ProductCatalogCommandGrpcService::new(provider.clone())
            .with_attached_values_write_port(provider),
        ProductCatalogGrpcBearerInterceptor::new(authentication)
            .with_additional_authenticator(attached_authentication),
    );
    let read_service = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(Arc::new(MockProductCatalogReadPort {
            tenant_id,
            product_id,
            variant_id: Uuid::new_v4(),
        })),
        ProductCatalogGrpcBearerInterceptor::from_bearer_token(
            "loopback-read-token",
            PortActor::service("trusted-product-catalog-conformance"),
        )
        .expect("read credential should be valid"),
    );
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(read_service)
            .add_service(server_service)
            .serve_with_incoming_shutdown(incoming, async {
                drop(shutdown_rx.await);
            })
            .await
            .expect("loopback Product command gRPC server should run");
    });

    let endpoint = Endpoint::from_shared(format!("http://{address}"))
        .expect("loopback endpoint should parse")
        .connect_timeout(Duration::from_secs(5));
    let remote = GrpcProductCatalogCommandProvider::connect(endpoint.clone())
        .await
        .expect("loopback Product command gRPC client should connect");
    let read = GrpcProductCatalogReadProvider::connect(endpoint.clone())
        .await
        .expect("loopback Product read gRPC client should connect")
        .with_bearer_token("loopback-read-token")
        .expect("read credential should be valid");
    let projection = read
        .read_product_projection(
            read_context(tenant_id),
            ProductProjectionRequest {
                product_id,
                locale: Some("en".to_string()),
                fallback_locale: None,
            },
        )
        .await
        .expect("the read credential must authorize a read");
    assert_eq!(projection.id, product_id);

    let write_context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("untrusted-caller"),
        "en",
        "corr-command",
    )
    .with_idempotency_key("idemp-create-product")
    .with_deadline(Duration::from_millis(5_000));

    let create_input = CreateProductInput {
        attribute_values: Vec::new(),
        translations: Vec::new(),
        variant_axes: Vec::new(),
        variants: Vec::new(),
        seller_id: None,
        vendor: None,
        product_type: None,
        shipping_profile_slug: None,
        primary_category_id: None,
        brands: Vec::new(),
        tags: Vec::new(),
        metadata: serde_json::json!({}),
        publish: true,
    };

    let unauthenticated = remote
        .create_product(write_context.clone(), create_input.clone())
        .await
        .expect_err("command calls without bearer token must fail");
    assert_eq!(unauthenticated.kind, PortErrorKind::Forbidden);

    let read_only = GrpcProductCatalogCommandProvider::connect(endpoint)
        .await
        .expect("loopback Product command gRPC client should connect")
        .with_bearer_token("loopback-read-token")
        .expect("read token format should be accepted");
    let denied = read_only
        .create_product(write_context.clone(), create_input.clone())
        .await
        .expect_err("the read credential must not authorize a command");
    assert_eq!(denied.kind, PortErrorKind::Forbidden);

    let remote = remote
        .with_bearer_token("loopback-command-token")
        .expect("bearer token should be accepted");
    let denied = remote
        .delete_attached_values(write_context.clone(), product_id)
        .await
        .unwrap_err();
    assert_eq!(denied.code, "product.attached_values_write_unavailable");
    let remote = remote.with_attached_values_authentication(
        ProductCatalogGrpcBearerToken::new("loopback-command-token").unwrap(),
    );
    let denied = remote
        .delete_attached_values(write_context.clone(), product_id)
        .await
        .unwrap_err();
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    let remote = remote.with_attached_values_authentication(attached_token.clone());
    let mut missing_key = write_context.clone();
    missing_key.idempotency_key = None;
    let denied = remote
        .delete_attached_values(missing_key, product_id)
        .await
        .unwrap_err();
    assert_eq!(denied.code, "port.idempotency_key_required");
    let denied = remote
        .update_attached_values(
            write_context.clone(),
            product_id,
            Some(serde_json::Value::Null),
        )
        .await
        .unwrap_err();
    assert_eq!(denied.code, "product.attached_values_invalid");
    let expected = Some(serde_json::json!({"tagline":"grpc"}));
    assert_eq!(
        remote
            .update_attached_values(write_context.clone(), product_id, expected.clone())
            .await
            .unwrap(),
        expected
    );
    remote
        .delete_attached_values(write_context.clone(), product_id)
        .await
        .unwrap();
    let remote = remote.with_authentication(attached_token);
    let denied = remote
        .delete_product(write_context.clone(), product_id)
        .await
        .unwrap_err();
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    let remote = remote.with_bearer_token("loopback-command-token").unwrap();

    let created = remote
        .create_product(write_context.clone(), create_input)
        .await
        .expect("create_product should succeed over gRPC loopback");
    assert_eq!(created.id, product_id);
    assert_eq!(created.tenant_id, tenant_id);
    assert_eq!(created.status, ProductStatus::Active);

    let variant_id = Uuid::new_v4();
    let stale = remote
        .delete_variant(
            write_context.clone().with_idempotency_key("delete-stale"),
            variant_id,
            "22".into(),
        )
        .await
        .expect_err("stale predecessor revision must reach the Product owner");
    assert_eq!(stale.kind, PortErrorKind::Conflict);
    assert_eq!(stale.code, "product.variant_revision_conflict");
    remote
        .delete_variant(
            write_context.clone().with_idempotency_key("delete-current"),
            variant_id,
            "23".into(),
        )
        .await
        .expect("the current revision should reach the Product owner unchanged");

    remote
        .delete_product(write_context, product_id)
        .await
        .expect("delete_product should succeed over gRPC loopback");

    if shutdown_tx.send(()).is_err() {
        // Server task already stopped before explicit shutdown.
    }
    server
        .await
        .expect("loopback Product command gRPC server task should stop");
}

#[async_trait]
impl ProductAttachedValuesWritePort for MockProductCatalogCommandPort {
    async fn update_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        values: Option<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>, PortError> {
        self.delete_attached_values(context, product_id).await?;
        Ok(values)
    }

    async fn delete_attached_values(
        &self,
        context: PortContext,
        product_id: Uuid,
    ) -> Result<(), PortError> {
        context.require_write_semantics()?;
        assert_eq!(
            context.actor,
            PortActor::service("trusted-product-attached-values")
        );
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert_eq!(product_id, self.product_id);
        assert_eq!(
            context.idempotency_key.as_deref(),
            Some("idemp-create-product")
        );
        Ok(())
    }
}

#[tokio::test]
async fn external_storefront_detail_requires_inventory_without_changing_owner_reads() {
    struct ConfirmedStock;

    #[async_trait]
    impl rustok_product::ProductStorefrontStockHydrator for ConfirmedStock {
        async fn hydrate_storefront_stock(
            &self,
            scope: PortContext,
            product: &mut ProductResponse,
        ) -> Result<(), PortError> {
            assert_eq!(scope.tenant_id, product.tenant_id.to_string());
            assert_eq!(scope.channel.as_deref(), Some("web"));
            assert!(
                scope
                    .deadline_ms
                    .is_some_and(|deadline| deadline > 0 && deadline <= 5_000)
            );
            assert_eq!(product.variants.len(), 1);
            product.variants[0].inventory_quantity = 5;
            product.variants[0].in_stock = true;
            Ok(())
        }
    }

    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    let owner = Arc::new(MockProductCatalogReadPort {
        tenant_id,
        product_id,
        variant_id: Uuid::new_v4(),
    });
    let runtime = ProductCatalogReadRuntime::external(owner);
    let ctx = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("trusted-product-catalog-conformance"),
        "en",
        "detail-stock",
    )
    .with_channel("web")
    .with_deadline(Duration::from_secs(5));
    let request = rustok_product::StorefrontProductProjectionRequest {
        subject: rustok_product::StorefrontProductProjectionSubject::ProductId { product_id },
        locale: Some("en".into()),
        fallback_locale: None,
        public_channel_slug: Some("web".into()),
    };
    let raw = runtime
        .read_port()
        .read_storefront_product_projection(ctx.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(raw.variants[0].inventory_quantity, 0);
    assert_eq!(
        runtime
            .read_storefront_detail(ctx.clone(), request.clone())
            .await
            .unwrap_err()
            .code,
        "product.storefront_stock_unavailable",
    );
    let bound = runtime.with_storefront_stock_hydrator(Arc::new(ConfirmedStock));
    let buyer = bound
        .read_storefront_detail(ctx.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(buyer.variants[0].inventory_quantity, 5);
    assert!(buyer.variants[0].in_stock);
    let missing = rustok_product::StorefrontProductProjectionRequest {
        subject: rustok_product::StorefrontProductProjectionSubject::ProductId {
            product_id: Uuid::new_v4(),
        },
        ..request
    };
    assert!(
        bound
            .read_storefront_detail(ctx, missing)
            .await
            .unwrap()
            .is_none()
    );
}
