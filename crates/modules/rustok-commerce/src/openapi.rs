use utoipa::OpenApi;
use utoipa::openapi::path::OperationBuilder;
use utoipa::openapi::request_body::RequestBodyBuilder;
use utoipa::openapi::response::{ResponseBuilder, ResponsesBuilder};
use utoipa::openapi::{Content, Ref};

#[cfg(feature = "marketplace-financial")]
#[path = "openapi_marketplace_financial.rs"]
mod marketplace_financial;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::controllers::admin::product_media::audit,
        crate::controllers::admin::product_media::backfill,
        crate::controllers::admin::product_media::releases,
        crate::controllers::store::list_products,
        crate::controllers::store::show_product,
        crate::controllers::store::list_regions,
        crate::controllers::store::list_shipping_options,
        crate::controllers::store::create_cart,
        crate::controllers::store::get_cart,
        crate::controllers::store::add_cart_line_item,
        crate::controllers::store::update_cart_line_item,
        crate::controllers::store::remove_cart_line_item,
        crate::controllers::store::create_payment_collection,
        crate::controllers::store::complete_cart_checkout,
        crate::controllers::store::get_order,
        crate::controllers::store::get_me,
        crate::controllers::admin::list_products,
        crate::controllers::admin::create_product,
        crate::controllers::admin::show_product,
        crate::controllers::admin::update_product,
        crate::controllers::admin::delete_product,
        crate::controllers::admin::publish_product,
        crate::controllers::admin::unpublish_product,
        crate::controllers::admin::archive_product,
        crate::controllers::admin::list_orders,
        crate::controllers::admin::show_order,
        crate::controllers::admin::mark_order_paid,
        crate::controllers::admin::ship_order,
        crate::controllers::admin::deliver_order,
        crate::controllers::admin::cancel_order,
        crate::controllers::admin::create_order_return,
        crate::controllers::admin::create_order_return_decision,
        crate::controllers::admin::create_order_change,
        crate::controllers::admin::list_order_changes,
        crate::controllers::admin::show_order_change,
        crate::controllers::admin::apply_order_change,
        crate::controllers::admin::cancel_order_change,
        crate::controllers::admin::list_order_returns,
        crate::controllers::admin::show_order_return,
        crate::controllers::admin::complete_order_return,
        crate::controllers::admin::cancel_order_return,
        crate::controllers::admin::list_payment_collections,
        crate::controllers::admin::show_payment_collection,
        crate::controllers::admin::authorize_payment_collection,
        crate::controllers::admin::capture_payment_collection,
        crate::controllers::admin::cancel_payment_collection,
        crate::controllers::admin::create_refund,
        crate::controllers::admin::list_refunds,
        crate::controllers::admin::show_refund,
        crate::controllers::admin::complete_refund,
        crate::controllers::admin::cancel_refund,
        crate::controllers::admin::create_fulfillment,
        crate::controllers::admin::list_fulfillments,
        crate::controllers::admin::show_fulfillment,
        crate::controllers::admin::ship_fulfillment,
        crate::controllers::admin::deliver_fulfillment,
        crate::controllers::admin::reopen_fulfillment,
        crate::controllers::admin::reship_fulfillment,
        crate::controllers::admin::cancel_fulfillment,
        crate::controllers::checkout_operations::list_checkout_operations,
        crate::controllers::checkout_operations::show_checkout_operation,
        crate::controllers::checkout_operations::compensate_checkout_operation,
        crate::controllers::checkout_operations::execute_checkout_reconciliation_action,
        crate::controllers::checkout_operations::list_checkout_reconciliation_actions,
        crate::controllers::checkout_operations::sweep_checkout_compensations,
        crate::controllers::return_completion_operations::list_return_completion_operations,
        crate::controllers::return_completion_operations::show_return_completion_operation,
        crate::controllers::return_completion_operations::retry_return_completion_operation,
        crate::controllers::reconciliation::list_reconciliation_required,
        crate::controllers::reconciliation::quarantine_stale_executing,
        crate::controllers::reconciliation::resolve_unknown_as_failed,
        crate::controllers::reconciliation::resolve_unknown_as_succeeded,
        crate::controllers::reconciliation::retry_local_persistence,
        crate::controllers::reconciliation::retry_create_label,
    ),
    components(
        schemas(
            rustok_web::ErrorBody,
            rustok_product_ports::ProductMediaAuditIssue,
            rustok_product_ports::ProductMediaAuditPage,
            rustok_product_ports::ProductMediaBackfillPage,
            rustok_product_ports::ProductMediaReleaseStatus,
            rustok_product_ports::ProductMediaReleasePage,
            crate::controllers::admin::product_media::AuditQuery,
            crate::controllers::admin::product_media::BackfillInput,
            crate::controllers::admin::product_media::ReleasesQuery,
            rustok_product_ports::dto::CreateProductInput,
            rustok_product_ports::dto::UpdateProductInput,
            rustok_product_ports::dto::ProductResponse,
            rustok_product_ports::dto::ProductTranslationInput,
            rustok_product_ports::dto::VariantAxisInput,
            rustok_product_ports::dto::VariantAxisConfigResponse,
            rustok_product_ports::dto::AxisAllowedValueResponse,
            rustok_product_ports::dto::VariantAxisValueResponse,
            rustok_product_ports::dto::VariantAxisValueInput,
            rustok_product_ports::dto::SetVariantAxesInput,
            rustok_product_ports::dto::ProductTranslationResponse,
            rustok_product_ports::dto::ProductImageResponse,
            rustok_product_ports::dto::PriceResponse,
            rustok_product_ports::dto::ProductStatus,
            crate::controllers::products::ListProductsParams,
            crate::controllers::store::StoreListProductsParams,
            crate::controllers::store::StoreContextQuery,
            crate::controllers::store::StoreCreateCartInput,
            crate::controllers::store::StoreCartResponse,
            crate::controllers::store::StoreUpdateCartInput,
            crate::controllers::store::StoreAddCartLineItemInput,
            crate::controllers::store::StoreUpdateCartLineItemInput,
            crate::controllers::store::StoreCreatePaymentCollectionInput,
            crate::controllers::store::StoreCompleteCartInput,
            rustok_cart_ports::CartResponse,
            rustok_cart_ports::CartLineItemResponse,
            rustok_region_ports::RegionResponse,
            rustok_customer_ports::CustomerResponse,
            rustok_fulfillment_ports::ShippingOptionResponse,
            rustok_payment_ports::PaymentCollectionResponse,
            rustok_payment_ports::PaymentResponse,
            rustok_order_ports::OrderResponse,
            rustok_order_ports::OrderLineItemResponse,
            rustok_order_ports::MarkPaidOrderInput,
            rustok_order_ports::ShipOrderInput,
            rustok_order_ports::DeliverOrderInput,
            rustok_order_ports::CancelOrderInput,
            rustok_order_ports::CreateOrderReturnInput,
            crate::CreateReturnDecisionInput,
            crate::ReturnDecisionResponse,
            rustok_order_ports::CreateOrderChangeInput,
            rustok_order_ports::ApplyOrderChangeInput,
            rustok_order_ports::CancelOrderChangeInput,
            rustok_order_ports::OrderChangeResponse,
            rustok_order_ports::CompleteOrderReturnInput,
            rustok_order_ports::CancelOrderReturnInput,
            rustok_order_ports::OrderReturnResponse,
            rustok_payment_ports::AuthorizePaymentInput,
            rustok_payment_ports::CapturePaymentInput,
            rustok_payment_ports::CancelPaymentInput,
            rustok_payment_ports::CreateRefundInput,
            rustok_payment_ports::CompleteRefundInput,
            rustok_payment_ports::CancelRefundInput,
            rustok_payment_ports::RefundResponse,
            crate::controllers::admin::ListPaymentCollectionsParams,
            crate::controllers::admin::ListRefundsParams,
            crate::controllers::admin::ListOrderChangesParams,
            crate::controllers::admin::ListOrderReturnsParams,
            rustok_fulfillment_ports::FulfillmentResponse,
            rustok_fulfillment_ports::ShipFulfillmentInput,
            rustok_fulfillment_ports::DeliverFulfillmentInput,
            rustok_fulfillment_ports::CancelFulfillmentInput,
            crate::controllers::admin::ListFulfillmentsParams,
            crate::dto::ResolveStoreContextInput,
            crate::dto::StoreContextResponse,
            crate::dto::CompleteCheckoutInput,
            crate::dto::CompleteCheckoutResponse,
            crate::controllers::admin::AdminOrderDetailResponse,
            crate::controllers::checkout_operations::AdminCheckoutOperationResponse,
            crate::controllers::checkout_operations::AdminCheckoutOperationListQuery,
            crate::controllers::checkout_operations::AdminCheckoutReconciliationActionInput,
            crate::controllers::checkout_operations::AdminCheckoutReconciliationActionListQuery,
            crate::controllers::checkout_operations::AdminCheckoutReconciliationActionResponse,
            crate::services::CheckoutReconciliationAction,
            crate::services::CheckoutReconciliationOutcome,
            crate::controllers::checkout_operations::AdminCheckoutCompensationSweepInput,
            crate::controllers::checkout_operations::AdminCheckoutCompensationSweepFailure,
            crate::controllers::checkout_operations::AdminCheckoutCompensationSweepResponse,
            crate::controllers::return_completion_operations::AdminListReturnCompletionOperationsParams,
            crate::services::ReturnCompletionOperationResponse,
            crate::controllers::reconciliation::ListReconciliationParams,
            crate::controllers::reconciliation::QuarantineStaleInput,
            crate::controllers::reconciliation::ResolveUnknownFailedInput,
            crate::controllers::reconciliation::ResolveUnknownSucceededInput,
            crate::controllers::reconciliation::QuarantineStaleResponse,
            crate::controllers::reconciliation::AdminReconciliationProviderOperationResponse,
            rustok_fulfillment_ports::FulfillmentProviderOperationResult,
        )
    ),
    modifiers(&CommerceOpenApiAddon),
    tags(
        (name = "commerce", description = "Ecommerce endpoints"),
        (name = "store", description = "Storefront ecommerce endpoints"),
        (name = "admin", description = "Administrative ecommerce endpoints")
    )
)]
pub struct CommerceApiDoc;

pub fn openapi_document() -> utoipa::openapi::OpenApi {
    let openapi = CommerceApiDoc::openapi();
    #[cfg(feature = "marketplace-financial")]
    {
        let mut openapi = openapi;
        openapi.merge(marketplace_financial::openapi_document());
        openapi
    }
    #[cfg(not(feature = "marketplace-financial"))]
    openapi
}

pub struct CommerceOpenApiAddon;

impl utoipa::Modify for CommerceOpenApiAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(path_item) = openapi.paths.paths.get_mut("/store/carts/{id}") {
            path_item.post.get_or_insert_with(|| {
                OperationBuilder::new()
                    .request_body(Some(
                        RequestBodyBuilder::new()
                            .content(
                                "application/json",
                                Content::new(Some(Ref::from_schema_name("StoreUpdateCartInput"))),
                            )
                            .build(),
                    ))
                    .responses(
                        ResponsesBuilder::new()
                            .response(
                                "200",
                                ResponseBuilder::new()
                                    .description("Updated cart context")
                                    .content(
                                        "application/json",
                                        Content::new(Some(Ref::from_schema_name(
                                            "StoreCartResponse",
                                        ))),
                                    ),
                            )
                            .build(),
                    )
                    .build()
            });
        }
    }
}
