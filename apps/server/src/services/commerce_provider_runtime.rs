use rustok_api::HostRuntimeContext;
#[cfg(any(
    feature = "mod-marketplace_seller",
    feature = "mod-marketplace_listing",
    feature = "mod-product"
))]
use std::sync::Arc;

use crate::services::server_runtime_context::ServerRuntimeContext;

// An explicitly selected Product capability (including withdrawal) is never
// replaced by the native default. Disabled modules cannot expose stale ports.
#[cfg(feature = "mod-product")]
fn select_product_capability<T: Clone + Send + Sync + 'static>(
    host: &HostRuntimeContext,
    server: &ServerRuntimeContext,
    selected: bool,
    fallback: Option<T>,
) -> Option<T> {
    if !selected {
        return None;
    }
    host.shared_get::<Option<T>>()
        .or_else(|| host.shared_get::<T>().map(Some))
        .or_else(|| server.shared_get::<Option<T>>())
        .unwrap_or_else(|| server.shared_get::<T>().or(fallback))
}

#[cfg(feature = "commerce-marketplace-financial")]
pub(crate) fn compose_marketplace_financial_runtime(
    db: sea_orm::DatabaseConnection,
    allocation: rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime,
    selected_commission: Option<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>,
    selected_ledger: Option<rustok_marketplace_balance_ports::MarketplaceLedgerRuntime>,
    selected_financial: Option<rustok_marketplace_ports::MarketplaceFinancialProviderRuntime>,
) -> rustok_commerce::MarketplaceFinancialRuntime {
    let commission = selected_commission.unwrap_or_else(|| {
        rustok_marketplace_commission::in_process_marketplace_commission_runtime(
            db.clone(),
            allocation.read_port(),
        )
    });
    let ledger = selected_ledger.unwrap_or_else(|| {
        rustok_marketplace_balance::in_process_marketplace_ledger_runtime(
            db,
            commission.read_port(),
        )
    });
    let financial = selected_financial.unwrap_or_else(|| {
        rustok_marketplace::in_process_marketplace_financial_provider_runtime(
            commission.command_port(),
            ledger.command_port(),
        )
    });
    rustok_commerce::MarketplaceFinancialRuntime::from_selected_ledger_runtime(
        allocation.command_port(),
        commission.command_port(),
        ledger,
        financial,
    )
}

#[cfg(feature = "commerce-marketplace-financial")]
pub(crate) fn ensure_marketplace_financial_runtime(
    server: &ServerRuntimeContext,
) -> rustok_commerce::MarketplaceFinancialRuntime {
    if let Some(runtime) = server.shared_get::<rustok_commerce::MarketplaceFinancialRuntime>() {
        return runtime;
    }
    let allocation = server
        .shared_get::<rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime>()
        .unwrap_or_else(|| {
            server.shared_get_or_insert(
                rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(
                    server.db_clone(),
                ),
            )
        });
    let runtime = compose_marketplace_financial_runtime(
        server.db_clone(),
        allocation,
        server.shared_get::<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>(),
        server.shared_get::<rustok_marketplace_balance_ports::MarketplaceLedgerRuntime>(),
        server.shared_get::<rustok_marketplace_ports::MarketplaceFinancialProviderRuntime>(),
    );
    server.shared_get_or_insert(runtime)
}

#[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
pub(crate) type SelectedPaymentAdminRead =
    std::sync::Arc<dyn rustok_payment_ports::PaymentAdminReadPort>;

/// One selection rule for early event listeners and later HTTP/GraphQL hosts.
#[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
pub(crate) fn select_payment_admin_read(
    server: &ServerRuntimeContext,
    enabled: bool,
    local: Option<Option<SelectedPaymentAdminRead>>,
) -> Option<SelectedPaymentAdminRead> {
    use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
    use rustok_payment_ports::{PaymentAdminReadRuntime, PaymentCommerceBinding};
    type Read = SelectedPaymentAdminRead;
    if !enabled {
        return None;
    }
    local
        .or_else(|| server.shared_get::<Option<Read>>())
        .or_else(|| {
            server
                .shared_get::<PaymentCommerceBinding>()
                .and_then(|binding| binding.admin_read())
                .map(Some)
        })
        .or_else(|| server.shared_get::<Read>().map(Some))
        .or_else(|| {
            server
                .shared_get::<PaymentAdminReadRuntime>()
                .map(|runtime| runtime.selected_read_port())
        })
        .or_else(|| {
            server
                .shared_get::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.selected_admin_read_port())
        })
        .unwrap_or_else(|| {
            Some(rustok_payment::in_process_payment_admin_read_port(
                server.db_clone(),
            ))
        })
}

#[cfg(feature = "commerce-marketplace-financial")]
pub(crate) type SelectedPaymentEventRead =
    std::sync::Arc<dyn rustok_payment_ports::PaymentProviderEventReadPort>;

#[cfg(feature = "commerce-marketplace-financial")]
pub(crate) fn select_payment_event_read(
    server: &ServerRuntimeContext,
    enabled: bool,
    local: Option<Option<SelectedPaymentEventRead>>,
) -> Option<SelectedPaymentEventRead> {
    use rustok_payment_ports::PaymentCommerceBinding;
    if !enabled {
        return None;
    }
    local
        .or_else(|| server.shared_get::<Option<SelectedPaymentEventRead>>())
        .or_else(|| {
            server
                .shared_get::<PaymentCommerceBinding>()
                .and_then(|b| b.provider_event_read())
                .map(Some)
        })
        .or_else(|| server.shared_get::<SelectedPaymentEventRead>().map(Some))
        .unwrap_or_else(|| {
            Some(rustok_payment::in_process_payment_provider_event_read_port(
                server.db_clone(),
            ))
        })
}

/// Attach the host-composed commerce provider registries and owner runtimes to a capability
/// runtime.
///
/// Values already installed in `ServerRuntimeContext` or `HostRuntimeContext` are always preserved
/// so external adapters registered by the host remain visible to every transport. When no provider
/// runtime exists, the process composes the deterministic built-in baseline once.
pub fn attach_commerce_provider_registries(
    host: HostRuntimeContext,
    server: &ServerRuntimeContext,
) -> crate::error::Result<HostRuntimeContext> {
    // `server` is only read by the feature-gated provider blocks below; keep the
    // parameter usage explicit so a build without those features stays warning-free.
    let _ = server;
    #[cfg(feature = "mod-payment")]
    let host = {
        let registry =
            match server.shared_get::<rustok_payment::providers::PaymentProviderRegistry>() {
                Some(registry) => registry,
                None => {
                    let registry =
                        crate::services::payment_provider_runtime::build_payment_provider_registry(
                            server,
                        )?;
                    server.shared_insert(registry.clone());
                    registry
                }
            };
        host.with_shared_value(registry)
    };

    #[cfg(feature = "mod-commerce")]
    let host = {
        use rustok_customer_ports::CustomerReadPort;
        use std::sync::Arc;

        let port = host
            .shared_get::<Arc<dyn CustomerReadPort>>()
            .or_else(|| server.shared_get::<Arc<dyn CustomerReadPort>>());
        #[cfg(feature = "mod-customer")]
        let port = port.or_else(|| {
            Some(rustok_customer::in_process_customer_read_port(
                server.db_clone(),
            ))
        });
        if let Some(port) = port {
            server.shared_insert(port.clone());
            host.with_shared_value(port)
        } else {
            host
        }
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-cart"))]
    let host = {
        type Transaction = rustok_commerce::CheckoutCartTransaction;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("cart"));
        let selected = if enabled {
            host.shared_get::<Option<Transaction>>()
                .or_else(|| host.shared_get::<Transaction>().map(Some))
                .or_else(|| server.shared_get::<Option<Transaction>>())
                .or_else(|| server.shared_get::<Transaction>().map(Some))
                .unwrap_or_else(|| Some(rustok_cart::in_process_cart_checkout_transaction_port()))
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        type Fence = std::sync::Arc<
            dyn rustok_payment_ports::CheckoutPaymentAdmissionFencePort<
                    sea_orm::DatabaseTransaction,
                >,
        >;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Fence>>()
                .or_else(|| host.shared_get::<Fence>().map(Some))
                .or_else(|| server.shared_get::<Option<Fence>>())
                .or_else(|| server.shared_get::<Fence>().map(Some))
                .unwrap_or_else(|| {
                    Some(rustok_payment::in_process_checkout_payment_admission_fence_port())
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    // The reverse Commerce-owned admission reader is selected independently.
    // An explicitly withheld reader is represented by an unavailable port
    // when composing native Payment commands so cancellation/refund can unwind.
    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let selected_checkout_admission = {
        type Admission = std::sync::Arc<dyn rustok_payment_ports::CheckoutExecutionAdmissionPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("commerce"));
        if enabled {
            host.shared_get::<Option<Admission>>()
                .or_else(|| host.shared_get::<Admission>().map(Some))
                .or_else(|| server.shared_get::<Option<Admission>>())
                .or_else(|| server.shared_get::<Admission>().map(Some))
                .unwrap_or_else(|| {
                    Some(rustok_commerce::checkout_execution_admission_port(
                        server.db_clone(),
                    ))
                })
        } else {
            None
        }
    };
    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = host.with_shared_value(selected_checkout_admission.clone());
    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let checkout_admission = selected_checkout_admission.unwrap_or_else(|| {
        std::sync::Arc::new(rustok_payment_ports::UnavailableCheckoutExecutionAdmissionPort)
    });

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let payment_bindings = host
        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
        .unwrap_or_default();

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_payment_ports::CheckoutPaymentExecutionPort;
        type Selected = std::sync::Arc<dyn CheckoutPaymentExecutionPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Selected>>()
                .or_else(|| payment_bindings.checkout_execution().map(Some))
                .or_else(|| host.shared_get::<Selected>().map(Some))
                .or_else(|| server.shared_get::<Option<Selected>>())
                .or_else(|| server.shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                    .and_then(|binding| binding.checkout_execution()).map(Some))
                .or_else(|| server.shared_get::<Selected>().map(Some))
                .unwrap_or_else(|| host.shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
                    .map(|registry| std::sync::Arc::new(rustok_payment::InProcessCheckoutPaymentExecutionPort::with_provider_registry(server.db_clone(), registry, checkout_admission.clone())) as Selected))
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_payment_ports::CheckoutPaymentCompensationPort;
        type Selected = std::sync::Arc<dyn CheckoutPaymentCompensationPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Selected>>()
                .or_else(|| payment_bindings.checkout_compensation().map(Some))
                .or_else(|| host.shared_get::<Selected>().map(Some))
                .or_else(|| server.shared_get::<Option<Selected>>())
                .or_else(|| server.shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                    .and_then(|binding| binding.checkout_compensation()).map(Some))
                .or_else(|| server.shared_get::<Selected>().map(Some))
                .unwrap_or_else(|| host.shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
                    .map(|registry| std::sync::Arc::new(rustok_payment::InProcessCheckoutPaymentCompensationPort::with_provider_registry(server.db_clone(), registry)) as Selected))
        } else {
            None
        };
        host.with_shared_value(selected)
    };
    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime;
        use rustok_payment_ports::{PaymentCollectionPort, PaymentCollectionRuntime};
        type Command = std::sync::Arc<dyn PaymentCollectionPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Command>>()
                .or_else(|| payment_bindings.collection().map(Some))
                .or_else(|| host.shared_get::<Command>().map(Some))
                .or_else(|| {
                    host.shared_get::<PaymentCollectionRuntime>()
                        .map(|runtime| runtime.selected_port())
                })
                .or_else(|| {
                    host.shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_collection_create_or_reuse_port())
                })
                .or_else(|| server.shared_get::<Option<Command>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                        .and_then(|binding| binding.collection())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Command>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<PaymentCollectionRuntime>()
                        .map(|runtime| runtime.selected_port())
                })
                .or_else(|| {
                    server
                        .shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_collection_create_or_reuse_port())
                })
                .unwrap_or_else(|| {
                    Some(rustok_payment::in_process_payment_collection_port(
                        server.db_clone(),
                    ))
                })
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(PaymentCollectionRuntime::new)
            .unwrap_or_else(PaymentCollectionRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
        use rustok_payment_ports::PaymentCartReadRuntime;
        type Read = std::sync::Arc<dyn rustok_payment_ports::PaymentCartReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Read>>()
                .or_else(|| payment_bindings.cart_read().map(Some))
                .or_else(|| host.shared_get::<Read>().map(Some))
                .or_else(|| {
                    host.shared_get::<PaymentCartReadRuntime>()
                        .map(|runtime| runtime.selected_read_port())
                })
                .or_else(|| {
                    host.shared_get::<CommercePaymentReadRuntime>()
                        .map(|runtime| runtime.selected_cart_read_port())
                })
                .or_else(|| server.shared_get::<Option<Read>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                        .and_then(|binding| binding.cart_read())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Read>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<PaymentCartReadRuntime>()
                        .map(|runtime| runtime.selected_read_port())
                })
                .or_else(|| {
                    server
                        .shared_get::<CommercePaymentReadRuntime>()
                        .map(|runtime| runtime.selected_cart_read_port())
                })
                .unwrap_or_else(|| {
                    Some(rustok_payment::in_process_payment_cart_read_port(
                        server.db_clone(),
                    ))
                })
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(PaymentCartReadRuntime::new)
            .unwrap_or_else(PaymentCartReadRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
        use rustok_payment_ports::PaymentAdminReadRuntime;
        type Read = std::sync::Arc<dyn rustok_payment_ports::PaymentAdminReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let local = host
            .shared_get::<Option<Read>>()
            .or_else(|| payment_bindings.admin_read().map(Some))
            .or_else(|| host.shared_get::<Read>().map(Some))
            .or_else(|| {
                host.shared_get::<PaymentAdminReadRuntime>()
                    .map(|runtime| runtime.selected_read_port())
            })
            .or_else(|| {
                host.shared_get::<CommercePaymentReadRuntime>()
                    .map(|runtime| runtime.selected_admin_read_port())
            });
        let selected = select_payment_admin_read(server, enabled, local);
        let runtime = selected
            .clone()
            .map(PaymentAdminReadRuntime::new)
            .unwrap_or_else(PaymentAdminReadRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
        use rustok_payment_ports::PaymentOrderReadRuntime;
        type Read = std::sync::Arc<dyn rustok_payment_ports::PaymentOrderReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Read>>()
                .or_else(|| payment_bindings.order_read().map(Some))
                .or_else(|| host.shared_get::<Read>().map(Some))
                .or_else(|| {
                    host.shared_get::<PaymentOrderReadRuntime>()
                        .map(|runtime| runtime.selected_read_port())
                })
                .or_else(|| {
                    host.shared_get::<CommercePaymentReadRuntime>()
                        .map(|runtime| runtime.selected_order_read_port())
                })
                .or_else(|| server.shared_get::<Option<Read>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                        .and_then(|binding| binding.order_read())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Read>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<PaymentOrderReadRuntime>()
                        .map(|runtime| runtime.selected_read_port())
                })
                .or_else(|| {
                    server
                        .shared_get::<CommercePaymentReadRuntime>()
                        .map(|runtime| runtime.selected_order_read_port())
                })
                .unwrap_or_else(|| {
                    Some(rustok_payment::in_process_payment_order_read_port(
                        server.db_clone(),
                    ))
                })
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(PaymentOrderReadRuntime::new)
            .unwrap_or_else(PaymentOrderReadRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime;
        use rustok_payment_ports::{
            PaymentAdminCollectionCommandPort, PaymentAdminCollectionCommandRuntime,
        };
        type Command = std::sync::Arc<dyn PaymentAdminCollectionCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Command>>()
                .or_else(|| payment_bindings.admin_collection_commands().map(Some))
                .or_else(|| host.shared_get::<Command>().map(Some))
                .or_else(|| {
                    host.shared_get::<PaymentAdminCollectionCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| {
                    host.shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_collection_command_port())
                })
                .or_else(|| server.shared_get::<Option<Command>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                        .and_then(|binding| binding.admin_collection_commands())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Command>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<PaymentAdminCollectionCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| {
                    server
                        .shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_collection_command_port())
                })
                .unwrap_or_else(|| {
                    host.shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
                        .map(|registry| {
                            rustok_payment::in_process_payment_admin_collection_command_port(
                                server.db_clone(),
                                registry,
                                checkout_admission.clone(),
                            )
                        })
                })
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(PaymentAdminCollectionCommandRuntime::new)
            .unwrap_or_else(PaymentAdminCollectionCommandRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime;
        use rustok_payment_ports::{
            PaymentAdminRefundCommandPort, PaymentAdminRefundCommandRuntime,
        };
        type Command = std::sync::Arc<dyn PaymentAdminRefundCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("payment"));
        let selected = if enabled {
            host.shared_get::<Option<Command>>()
                .or_else(|| payment_bindings.admin_refund_commands().map(Some))
                .or_else(|| host.shared_get::<Command>().map(Some))
                .or_else(|| {
                    host.shared_get::<PaymentAdminRefundCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| {
                    host.shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_refund_command_port())
                })
                .or_else(|| server.shared_get::<Option<Command>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
                        .and_then(|binding| binding.admin_refund_commands())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Command>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<PaymentAdminRefundCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| {
                    server
                        .shared_get::<CommercePaymentCommandRuntime>()
                        .map(|runtime| runtime.selected_refund_command_port())
                })
                .unwrap_or_else(|| {
                    host.shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
                        .map(|registry| {
                            rustok_payment::in_process_payment_admin_refund_command_port(
                                server.db_clone(),
                                registry,
                            )
                        })
                })
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(PaymentAdminRefundCommandRuntime::new)
            .unwrap_or_else(PaymentAdminRefundCommandRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
        let runtime = CommercePaymentReadRuntime::new(
            require_host_runtime::<rustok_payment_ports::PaymentAdminReadRuntime>(
                &host,
                "PaymentAdminReadRuntime",
                "CommercePaymentReadRuntime",
            )?,
            require_host_runtime::<rustok_payment_ports::PaymentOrderReadRuntime>(
                &host,
                "PaymentOrderReadRuntime",
                "CommercePaymentReadRuntime",
            )?,
            require_host_runtime::<rustok_payment_ports::PaymentCartReadRuntime>(
                &host,
                "PaymentCartReadRuntime",
                "CommercePaymentReadRuntime",
            )?,
        );
        // Do not cache native defaults in the server registry across distinct host selections.
        host.with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime;

        let runtime = CommercePaymentCommandRuntime::new(
            require_host_runtime::<rustok_payment_ports::PaymentCollectionRuntime>(
                &host,
                "PaymentCollectionRuntime",
                "CommercePaymentCommandRuntime",
            )?,
            require_host_runtime::<rustok_payment_ports::PaymentAdminCollectionCommandRuntime>(
                &host,
                "PaymentAdminCollectionCommandRuntime",
                "CommercePaymentCommandRuntime",
            )?,
            require_host_runtime::<rustok_payment_ports::PaymentAdminRefundCommandRuntime>(
                &host,
                "PaymentAdminRefundCommandRuntime",
                "CommercePaymentCommandRuntime",
            )?,
        );
        host.with_shared_value(runtime)
    };

    #[cfg(feature = "mod-fulfillment")]
    let host = {
        let registry = server
            .shared_get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            .unwrap_or_else(|| {
                let registry = rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider();
                server.shared_insert(registry.clone());
                registry
            });
        host.with_shared_value(registry)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]
    let host = {
        use rustok_fulfillment_ports::{
            CheckoutFulfillmentExecutionBinding, CheckoutFulfillmentExecutionPort,
        };
        type Execution = Arc<dyn CheckoutFulfillmentExecutionPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("fulfillment"));
        let selected = if !enabled {
            None
        } else if let Some(explicit) = host.shared_get::<Option<Execution>>() {
            explicit
        } else if let Some(registered) = host
            .shared_get::<CheckoutFulfillmentExecutionBinding>()
            .and_then(|binding| binding.port())
            .or_else(|| host.shared_get::<Execution>())
        {
            Some(registered)
        } else {
            server.shared_get::<Option<Execution>>().unwrap_or_else(|| {
                server
                    .shared_get::<CheckoutFulfillmentExecutionBinding>()
                    .and_then(|binding| binding.port())
                    .or_else(|| server.shared_get::<Execution>())
                    .or_else(|| {
                        Some(
                            rustok_fulfillment::in_process_checkout_fulfillment_execution_port(
                                host.db_clone(),
                            ),
                        )
                    })
            })
        };
        // A generated default belongs only to this host. Explicit withdrawal
        // masks stale registrations rather than rebuilding another authority.
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommerceShippingOptionReadRuntime;
        use rustok_fulfillment_ports::ShippingOptionReadBinding;

        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("fulfillment"));
        let selected = if !enabled {
            None
        } else if let Some(explicit) = host.shared_get::<Option<ShippingOptionReadBinding>>() {
            explicit.map(|binding| {
                CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin)
            })
        } else if let Some(registered) = host
            .shared_get::<ShippingOptionReadBinding>()
            .map(|binding| {
                CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin)
            })
            .or_else(|| host.shared_get::<CommerceShippingOptionReadRuntime>())
        {
            server.shared_insert(registered.clone());
            Some(registered)
        } else {
            server
                .shared_get::<Option<ShippingOptionReadBinding>>()
                .map(|selected| {
                    selected.map(|binding| {
                        CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin)
                    })
                })
                .unwrap_or_else(|| {
                    server
                        .shared_get::<CommerceShippingOptionReadRuntime>()
                        .or_else(|| {
                            Some(CommerceShippingOptionReadRuntime::new(
                                rustok_fulfillment::in_process_shipping_option_read_port(
                                    server.db_clone(),
                                ),
                                rustok_fulfillment::in_process_shipping_option_admin_read_port(
                                    server.db_clone(),
                                ),
                            ))
                        })
                })
        };
        let binding = selected
            .as_ref()
            .map(CommerceShippingOptionReadRuntime::binding);
        host.with_shared_value(binding).with_shared_value(
            selected.unwrap_or_else(CommerceShippingOptionReadRuntime::unavailable),
        )
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]
    let host = {
        use rustok_fulfillment_ports::{
            ShippingOptionAdminCommandBinding, ShippingOptionAdminCommandPort,
            ShippingOptionAdminCommandRuntime,
        };
        type Write = Arc<dyn ShippingOptionAdminCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("fulfillment"));
        let selected = if !enabled {
            None
        } else if let Some(explicit) = host.shared_get::<Option<Write>>() {
            explicit.map(ShippingOptionAdminCommandRuntime::from_module_writer)
        } else if let Some(registered) = host
            .shared_get::<ShippingOptionAdminCommandBinding>()
            .and_then(|binding| binding.writer())
            .or_else(|| host.shared_get::<Write>())
            .map(ShippingOptionAdminCommandRuntime::from_module_writer)
            .or_else(|| host.shared_get::<ShippingOptionAdminCommandRuntime>())
        {
            server.shared_insert(registered.clone());
            Some(registered)
        } else {
            server
                .shared_get::<Option<Write>>()
                .map(|selected| selected.map(ShippingOptionAdminCommandRuntime::from_module_writer))
                .unwrap_or_else(|| {
                    server
                        .shared_get::<ShippingOptionAdminCommandRuntime>()
                        .or_else(|| {
                            Some(ShippingOptionAdminCommandRuntime::new(
                                rustok_fulfillment::in_process_shipping_option_admin_command_port(
                                    server.db_clone(),
                                ),
                            ))
                        })
                })
        };
        let writer = selected
            .as_ref()
            .map(ShippingOptionAdminCommandRuntime::command_port);
        host.with_shared_value(writer).with_shared_value(
            selected.unwrap_or_else(ShippingOptionAdminCommandRuntime::unavailable),
        )
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommerceFulfillmentLifecycleReadRuntime;
        use rustok_fulfillment_ports::{FulfillmentLifecycleReadBinding, FulfillmentReadPort};

        type Read = Arc<dyn FulfillmentReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("fulfillment"));
        let selected = if !enabled {
            None
        } else if let Some(explicit) = host.shared_get::<Option<Read>>() {
            explicit
                .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
                .map(|runtime| runtime.fulfillment_read_port())
        } else if let Some(registered) = host
            .shared_get::<FulfillmentLifecycleReadBinding>()
            .and_then(|binding| binding.reader())
            .or_else(|| host.shared_get::<Read>())
            .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
            .or_else(|| host.shared_get::<CommerceFulfillmentLifecycleReadRuntime>())
        {
            // Preserve the explicitly registered server-wide owner across host composition.
            // A host-local optional withdrawal never rewrites the registered server authority.
            server.shared_insert(registered.clone());
            Some(registered.fulfillment_read_port())
        } else {
            server
                .shared_get::<Option<Read>>()
                .map(|selected| {
                    selected
                        .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
                        .map(|runtime| runtime.fulfillment_read_port())
                })
                .unwrap_or_else(|| {
                    server
                        .shared_get::<CommerceFulfillmentLifecycleReadRuntime>()
                        .map(|runtime| runtime.fulfillment_read_port())
                        .or_else(|| {
                            Some(rustok_fulfillment::in_process_fulfillment_read_port(
                                server.db_clone(),
                            ))
                        })
                })
        };
        let runtime = selected
            .clone()
            .map(CommerceFulfillmentLifecycleReadRuntime::new)
            .unwrap_or_else(CommerceFulfillmentLifecycleReadRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let order_bindings = host
        .shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .unwrap_or_default();

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        use rustok_commerce::graphql_runtime::CommerceOrderReadRuntime;
        type Read = std::sync::Arc<dyn rustok_order_ports::OrderReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let selected = if enabled {
            let explicit = host
                .shared_get::<Option<Read>>()
                .or_else(|| order_bindings.read().map(Some))
                .or_else(|| host.shared_get::<Read>().map(Some))
                .or_else(|| {
                    host.shared_get::<CommerceOrderReadRuntime>()
                        .map(|runtime| runtime.selected_order_read_port())
                })
                .or_else(|| server.shared_get::<Option<Read>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                        .and_then(|binding| binding.read())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Read>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<CommerceOrderReadRuntime>()
                        .map(|runtime| runtime.selected_order_read_port())
                });
            match explicit {
                Some(selected) => selected,
                // A different Order authority is not proof of native storage.
                None if host
                    .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                    .is_some()
                    || server.shared_contains::<rustok_order_ports::OrderCommerceBinding>() =>
                {
                    None
                }
                None => {
                    let events = host
                        .shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .ok_or_else(|| {
                            composition_unavailable(
                                "TransactionalEventBus",
                                "CommerceOrderReadRuntime",
                            )
                        })?;
                    Some(rustok_order::in_process_order_read_port_with_runtime(
                        server.db_clone(),
                        events,
                        host.shared_get(),
                    ))
                }
            }
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(CommerceOrderReadRuntime::new)
            .unwrap_or_else(CommerceOrderReadRuntime::unavailable);
        // Selected native capabilities belong to this host, not a cached default
        // that can be mistaken for authority on a later host selection.
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let (host, native_order_admin) = {
        use rustok_order_ports::OrderAdminCommandRuntime;
        type Command = std::sync::Arc<dyn rustok_order_ports::OrderAdminCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let (selected, native) = if enabled {
            let explicit = host
                .shared_get::<Option<Command>>()
                .or_else(|| order_bindings.admin_commands().map(Some))
                .or_else(|| host.shared_get::<Command>().map(Some))
                .or_else(|| {
                    host.shared_get::<OrderAdminCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| server.shared_get::<Option<Command>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                        .and_then(|binding| binding.admin_commands())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Command>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<OrderAdminCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                });
            match explicit {
                Some(selected) => (selected, false),
                None if host
                    .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                    .is_some()
                    || server.shared_contains::<rustok_order_ports::OrderCommerceBinding>() =>
                {
                    (None, false)
                }
                None => {
                    let events = host
                        .shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .ok_or_else(|| {
                            composition_unavailable(
                                "TransactionalEventBus",
                                "OrderAdminCommandRuntime",
                            )
                        })?;
                    (
                        Some(
                            rustok_order::in_process_order_admin_command_port_with_runtime(
                                server.db_clone(),
                                events,
                                host.shared_get(),
                            ),
                        ),
                        true,
                    )
                }
            }
        } else {
            (None, false)
        };
        let runtime = selected
            .clone()
            .map(OrderAdminCommandRuntime::new)
            .unwrap_or_else(OrderAdminCommandRuntime::unavailable);
        (
            host.with_shared_value(selected).with_shared_value(runtime),
            native,
        )
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        use rustok_order_ports::OrderPostOrderCommandRuntime;
        type Command = std::sync::Arc<dyn rustok_order_ports::OrderPostOrderCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let selected = if enabled {
            let explicit = host
                .shared_get::<Option<Command>>()
                .or_else(|| order_bindings.post_order_commands().map(Some))
                .or_else(|| host.shared_get::<Command>().map(Some))
                .or_else(|| {
                    host.shared_get::<OrderPostOrderCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                })
                .or_else(|| server.shared_get::<Option<Command>>())
                .or_else(|| {
                    server
                        .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                        .and_then(|binding| binding.post_order_commands())
                        .map(Some)
                })
                .or_else(|| server.shared_get::<Command>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<OrderPostOrderCommandRuntime>()
                        .map(|runtime| runtime.selected_command_port())
                });
            match explicit {
                Some(selected) => selected,
                None if host
                    .shared_get::<rustok_order_ports::OrderCommerceBinding>()
                    .is_some()
                    || server.shared_contains::<rustok_order_ports::OrderCommerceBinding>() =>
                {
                    None
                }
                None => {
                    let events = host
                        .shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .ok_or_else(|| {
                            composition_unavailable(
                                "TransactionalEventBus",
                                "OrderPostOrderCommandRuntime",
                            )
                        })?;
                    Some(
                        rustok_order::in_process_order_post_order_command_port_with_runtime(
                            server.db_clone(),
                            events,
                            host.shared_get(),
                        ),
                    )
                }
            }
        } else {
            None
        };
        let runtime = selected
            .clone()
            .map(OrderPostOrderCommandRuntime::new)
            .unwrap_or_else(OrderPostOrderCommandRuntime::unavailable);
        host.with_shared_value(selected).with_shared_value(runtime)
    };

    #[cfg(feature = "commerce-marketplace-financial")]
    let host = {
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("commerce") && registry.contains("payment"))
            && !server.settings().runtime.is_registry_only();
        let local = host
            .shared_get::<Option<SelectedPaymentEventRead>>()
            .or_else(|| payment_bindings.provider_event_read().map(Some))
            .or_else(|| host.shared_get::<SelectedPaymentEventRead>().map(Some));
        host.with_shared_value(select_payment_event_read(server, enabled, local))
    };
    #[cfg(all(feature = "commerce-marketplace-financial", feature = "mod-payment"))]
    let host_financial_override = host
        .shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()
        .is_some()
        || host
            .shared_get::<rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime>()
            .is_some()
        || host
            .shared_get::<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>()
            .is_some()
        || host
            .shared_get::<rustok_marketplace_balance_ports::MarketplaceLedgerRuntime>()
            .is_some()
        || host
            .shared_get::<rustok_marketplace_ports::MarketplaceFinancialProviderRuntime>()
            .is_some()
        || server
            .shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()
            .is_some_and(|runtime| {
                let selected = host
                    .shared_get::<Option<SelectedPaymentAdminRead>>()
                    .flatten();
                match (runtime.selected_payment_read(), selected) {
                    (Some(left), Some(right)) => !std::sync::Arc::ptr_eq(&left, &right),
                    (None, None) => false,
                    _ => true,
                }
            });
    #[cfg(feature = "commerce-marketplace-financial")]
    let host = {
        // Host override wins; a host-selected Allocation does not inherit a stale
        // cached native financial chain from a different composition.
        let runtime = host.shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()
            .or_else(|| {
                let host_allocation = host.shared_get::<rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime>();
                let host_commission = host.shared_get::<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>();
                let host_ledger = host.shared_get::<rustok_marketplace_balance_ports::MarketplaceLedgerRuntime>();
                let host_financial = host.shared_get::<rustok_marketplace_ports::MarketplaceFinancialProviderRuntime>();
                if host_allocation.is_none() && host_commission.is_none() && host_ledger.is_none() {
                    return host_financial.map(|selected| ensure_marketplace_financial_runtime(server).with_financial_provider(selected));
                }
                let host_commission = if host_allocation.is_none() {
                    host_commission.or_else(|| server.shared_get::<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>())
                } else { host_commission };
                let allocation = host_allocation.or_else(|| server.shared_get::<rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime>())
                    .unwrap_or_else(|| rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(server.db_clone()));
                // A host Allocation override never captures a cached Commission provider from another binding.
                Some(compose_marketplace_financial_runtime(server.db_clone(), allocation, host_commission, host_ledger, host_financial))
            })
            .unwrap_or_else(|| ensure_marketplace_financial_runtime(server))
            .with_payment_read(host.shared_get::<Option<SelectedPaymentAdminRead>>().flatten())
            .with_payment_event_read(host.shared_get::<Option<SelectedPaymentEventRead>>().flatten());
        // Expose the same pair that is bound to checkout. A command-only external
        // override remains command-only; never fabricate a native read side for it.
        let host = match runtime.ledger_runtime() {
            Some(ledger) => host.with_shared_value(ledger),
            None => host,
        };
        host.with_shared_value(runtime.financial_provider_runtime())
            .with_shared_value(runtime)
    };

    #[cfg(feature = "mod-marketplace_payout")]
    let host = {
        use rustok_marketplace_payout_ports::MarketplacePayoutRuntime;
        let registry = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>());
        if registry
            .as_ref()
            .is_some_and(|r| !r.contains("marketplace_payout"))
        {
            host
        } else if let Some(selected) = host
            .shared_get::<MarketplacePayoutRuntime>()
            .or_else(|| server.shared_get::<MarketplacePayoutRuntime>())
        {
            // Explicit Payout provider wins; it owns its own Ledger selection.
            host.with_shared_value(selected)
        } else if registry
            .as_ref()
            .is_some_and(|r| !r.contains("marketplace_balance"))
        {
            host
        } else {
            // The financial host already selected a Ledger pair. Never construct
            // a native read side for a command-only override.
            #[cfg(feature = "commerce-marketplace-financial")]
            let ledger = host
                .shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()
                .and_then(|runtime| runtime.ledger_runtime());
            // Payout can also be mounted without Commerce's financial feature.
            #[cfg(not(feature = "commerce-marketplace-financial"))]
            let ledger = {
                use rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime;
                use rustok_marketplace_balance_ports::MarketplaceLedgerRuntime;
                use rustok_marketplace_commission_ports::MarketplaceCommissionRuntime;
                let host_allocation = host.shared_get::<MarketplaceAllocationRuntime>();
                let host_commission = host.shared_get::<MarketplaceCommissionRuntime>();
                let selected = host.shared_get::<MarketplaceLedgerRuntime>().or_else(|| {
                    if host_allocation.is_none() && host_commission.is_none() {
                        server.shared_get::<MarketplaceLedgerRuntime>()
                    } else {
                        None
                    }
                });
                Some(selected.unwrap_or_else(|| {
                    let commission = host_commission.or_else(|| {
                        if host_allocation.is_none() { server.shared_get::<MarketplaceCommissionRuntime>() }
                        else { None }
                    }).unwrap_or_else(|| {
                        let allocation = host_allocation.or_else(|| server.shared_get::<MarketplaceAllocationRuntime>())
                            .unwrap_or_else(|| rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(server.db_clone()));
                        rustok_marketplace_commission::in_process_marketplace_commission_runtime(server.db_clone(), allocation.read_port())
                    });
                    rustok_marketplace_balance::in_process_marketplace_ledger_runtime(server.db_clone(), commission.read_port())
                }))
            };
            match ledger {
                Some(ledger) => {
                    let selected = rustok_marketplace_payout::in_process_marketplace_payout_runtime(
                        server.db_clone(),
                        ledger.read_port(),
                    );
                    host.with_shared_value(ledger).with_shared_value(selected)
                }
                None => host,
            }
        }
    };

    #[cfg(feature = "mod-marketplace_seller")]
    let host = if host
        .shared_get::<rustok_core::ModuleRegistry>()
        .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
        .is_some_and(|registry| !registry.contains("marketplace_seller"))
    {
        host
    } else {
        let runtime = host
            .shared_get::<rustok_marketplace_seller_ports::MarketplaceSellerRuntime>()
            .or_else(|| {
                server.shared_get::<rustok_marketplace_seller_ports::MarketplaceSellerRuntime>()
            })
            .unwrap_or_else(|| {
                let events = super::event_bus::transactional_event_bus_from_context(server);
                let service = Arc::new(rustok_marketplace_seller::MarketplaceSellerService::new(
                    server.db_clone(),
                    events,
                ));
                let read_port: Arc<dyn rustok_marketplace_seller_ports::MarketplaceSellerReadPort> =
                    service.clone();
                let command_port: Arc<
                    dyn rustok_marketplace_seller_ports::MarketplaceSellerCommandPort,
                > = service.clone();
                let runtime = rustok_marketplace_seller_ports::MarketplaceSellerRuntime::new(
                    read_port,
                    command_port,
                )
                .with_operational_read_port(service);
                // Only the selected host owns this synthesized native binding.
                runtime
            });
        host.with_shared_value(runtime)
    };

    // The selected registry, not a cached native provider, owns availability.
    // A disabled Channel cannot be revived through a bare compatibility slot.
    let channel_enabled = host
        .shared_get::<rustok_core::ModuleRegistry>()
        .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
        .is_none_or(|registry| registry.contains("channel"));
    type Active = std::sync::Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
    let host = if channel_enabled {
        host
    } else {
        host.with_shared_value::<Option<Active>>(None)
            .with_shared_value::<Option<std::sync::Arc<dyn rustok_channel_ports::ChannelShopRoutesReadPort>>>(None)
    };

    #[cfg(feature = "mod-pricing")]
    let pricing_channel = {
        type Channel = rustok_pricing::PricingChannelRuntime;
        channel_enabled
            .then(|| {
                host.shared_get::<Option<Channel>>()
                    .or_else(|| host.shared_get::<Channel>().map(Some))
                    .or_else(|| server.shared_get::<Option<Channel>>())
                    .or_else(|| server.shared_get::<Channel>().map(Some))
                    .flatten()
            })
            .flatten()
            .map(|runtime| {
                // A full selected Pricing bundle retains its exact active reader.
                // Only an authoritative host withdrawal removes it here.
                if matches!(host.shared_get::<Option<Active>>(), Some(None)) {
                    runtime.with_active_selection(None)
                } else {
                    runtime
                }
            })
    };

    #[cfg(feature = "mod-product")]
    let existing_product_catalog = host
        .shared_get::<rustok_product::ProductCatalogReadRuntime>()
        .or_else(|| server.shared_get::<rustok_product::ProductCatalogReadRuntime>());

    #[cfg(all(feature = "mod-product", feature = "mod-pricing"))]
    let product_pricing_reference = if host
        .shared_get::<rustok_core::ModuleRegistry>()
        .is_some_and(|registry| !registry.contains("product"))
    {
        None
    } else {
        match existing_product_catalog.as_ref() {
            Some(runtime) => runtime.variant_pricing_reference_port(),
            None => Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        }
    };

    #[cfg(feature = "mod-product")]
    let product_pricing = {
        #[cfg(feature = "mod-pricing")]
        {
            server
                .shared_get::<rustok_core::events::TransactionalEventBus>()
                .map(|event_bus| {
                    rustok_pricing::in_process_product_pricing_port(
                        product_pricing_reference.clone(),
                        event_bus,
                        pricing_channel.clone(),
                    )
                })
        }
        #[cfg(not(feature = "mod-pricing"))]
        {
            None
        }
    };

    #[cfg(feature = "mod-product")]
    let product_transaction_reference = match existing_product_catalog.as_ref() {
        Some(runtime) => runtime.variant_inventory_transaction_port(),
        None => Some(rustok_product::in_process_product_variant_inventory_transaction_port()),
    };

    #[cfg(feature = "mod-product")]
    let product_inventory = {
        #[cfg(feature = "mod-inventory")]
        {
            server
                .shared_get::<rustok_core::events::TransactionalEventBus>()
                .map(|events| {
                    rustok_inventory::in_process_product_inventory_port_with_product_reference(
                        server.db_clone(),
                        events,
                        rustok_inventory::InventoryProductAvailabilityRuntime::new(None)
                            .with_native_reference(product_transaction_reference.clone()),
                    )
                })
        }
        #[cfg(not(feature = "mod-inventory"))]
        {
            None
        }
    };

    #[cfg(feature = "mod-product")]
    let product_taxonomy = Some(
        host.shared_get::<rustok_product::ports::SharedProductTaxonomyPort>()
            .or_else(|| host.shared_get::<rustok_product::ports::ProductTaxonomyPortFactory>()
                .map(|factory| (factory.0)(server.db_clone())))
            .or_else(|| server.shared_get::<rustok_product::ports::SharedProductTaxonomyPort>())
            .or_else(|| server.shared_get::<rustok_product::ports::ProductTaxonomyPortFactory>()
                .map(|factory| (factory.0)(server.db_clone())))
            .unwrap_or_else(|| {
                rustok_distribution::in_process_product_taxonomy_port_with_cleanup(
                    server.db_clone(),
                    host.shared_get::<rustok_taxonomy::SharedTaxonomyCategoryDeleteCleanupPort>()
                        .or_else(|| server.shared_get::<rustok_taxonomy::SharedTaxonomyCategoryDeleteCleanupPort>()),
                )
            }),
    );

    #[cfg(feature = "mod-product")]
    let host = {
        use super::field_definition_registry_bootstrap::{
            SelectedProductFlexSchema, select_product_flex_schema,
        };
        let local_flex_schema = host
            .shared_get::<Option<SelectedProductFlexSchema>>()
            .or_else(|| host.shared_get::<SelectedProductFlexSchema>().map(Some));
        let runtime = match existing_product_catalog {
            Some(runtime) => {
                let selection = local_flex_schema.or_else(|| {
                    // A full explicit host runtime has its own composition.
                    // For the cached server runtime, check its authoritative slot.
                    if host
                        .shared_get::<rustok_product::ProductCatalogReadRuntime>()
                        .is_some()
                    {
                        None
                    } else {
                        server
                            .shared_get::<Option<SelectedProductFlexSchema>>()
                            .or_else(|| server.shared_get::<SelectedProductFlexSchema>().map(Some))
                    }
                });
                if selection
                    .as_ref()
                    .is_some_and(|selected| !runtime.matches_selected_flex_schema(selected))
                {
                    return Err(crate::error::Error::Message(
                        "Product runtime conflicts with selected Flex schema authority".into(),
                    ));
                }
                Some(runtime)
            }
            None => match server.shared_get::<rustok_core::events::TransactionalEventBus>() {
                None => None,
                Some(event_bus) => {
                    let registry = host
                        .shared_get::<rustok_core::ModuleRegistry>()
                        .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>());
                    let flex_schema = select_product_flex_schema(
                        server,
                        &event_bus,
                        registry.as_ref(),
                        local_flex_schema,
                    )?;
                    let runtime =
                        rustok_product::ProductCatalogReadRuntime::in_process_with_flex_schema(
                            server.db_clone(),
                            event_bus,
                            product_pricing.clone(),
                            product_inventory.clone(),
                            product_taxonomy.clone(),
                            flex_schema,
                        );
                    Some(match product_transaction_reference.clone() {
                        Some(reference) => {
                            runtime.with_variant_inventory_transaction_port(reference)
                        }
                        None => runtime,
                    })
                }
            },
        };
        match runtime {
            Some(runtime) => {
                server.shared_insert(runtime.clone());
                let list =
                    rustok_distribution::product_index::compose_product_storefront_catalog_list(
                        &runtime,
                    );
                server.shared_insert(list.clone());
                // Publish a pure contract binding for consumers that must not
                // depend on the Product owner runtime. A stale host binding is
                // cleared when the deployment does not select Product.
                let selected = host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_none_or(|registry| registry.contains("product"));
                let read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> =
                    select_product_capability(&host, server, selected, Some(runtime.read_port()));
                let schema_port =
                    select_product_capability(&host, server, selected, runtime.schema_read_port());
                let detail_port = select_product_capability(
                    &host,
                    server,
                    selected,
                    Some(runtime.storefront_detail_read_port()),
                );
                let http_read = select_product_capability(
                    &host,
                    server,
                    selected,
                    runtime.storefront_http_read_port(),
                );
                let selected_list =
                    select_product_capability(&host, server, selected, Some(list.clone()));
                let structural_port: Option<
                    Arc<rustok_product::NativeProductStructuralReferencePort>,
                > = selected
                    .then(|| runtime.structural_reference_port())
                    .flatten();
                host.with_shared_value(runtime)
                    .with_shared_value(list)
                    .with_shared_value(read_port)
                    .with_shared_value(schema_port)
                    .with_shared_value(detail_port)
                    .with_shared_value(http_read)
                    .with_shared_value(selected_list)
                    .with_shared_value(structural_port)
            }
            None => {
                let selected = host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_none_or(|registry| registry.contains("product"));
                let capability_0 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>,
                );
                let capability_1 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>,
                );
                let capability_2 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>,
                );
                let capability_3 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>>,
                );
                let capability_4 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<rustok_product_ports::ProductStorefrontCatalogListRuntime>,
                );
                host.with_shared_value(capability_0)
                    .with_shared_value(capability_1)
                    .with_shared_value(capability_2)
                    .with_shared_value(capability_3)
                    .with_shared_value(capability_4)
                    .with_shared_value(
                        None::<Arc<rustok_product::NativeProductStructuralReferencePort>>,
                    )
            }
        }
    };

    #[cfg(feature = "mod-inventory")]
    let host = {
        type Reference = rustok_inventory::InventoryProductAvailabilityRuntime;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("inventory") && registry.contains("product"));
        let selected: Option<Reference> = if !enabled {
            None
        } else {
            host.shared_get::<Option<Reference>>()
                .or_else(|| host.shared_get::<Reference>().map(Some))
                .or_else(|| server.shared_get::<Option<Reference>>())
                .or_else(|| server.shared_get::<Reference>().map(Some))
                .unwrap_or_else(|| {
                    // A separately selected public reader may be a remote owner. Do not grant it
                    // a native transaction proof merely because a local catalog runtime exists.
                    // A deployment can explicitly bind its Inventory reference above.
                    let product_runtime = host
                        .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
                        .flatten()
                        .and_then(|reader| {
                            host.shared_get::<rustok_product::ProductCatalogReadRuntime>()
                                .filter(|runtime| Arc::ptr_eq(&reader, &runtime.read_port()))
                        });
                    let provider = product_runtime
                        .as_ref()
                        .and_then(|runtime| runtime.variant_inventory_reference_read_port());
                    let transaction_provider = product_runtime
                        .as_ref()
                        .and_then(|runtime| runtime.variant_inventory_transaction_port());
                    Some(Reference::new(provider).with_native_reference(transaction_provider))
                })
        };
        let legacy = selected.clone().unwrap_or_default();
        host.with_shared_value(selected).with_shared_value(legacy)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    let host = {
        type Shipment =
            rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>;
        type Preparation = Arc<dyn rustok_inventory_ports::InventoryShipmentPreparationPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("inventory") && registry.contains("product"));
        let preparation_only = host
            .shared_get::<Option<Preparation>>()
            .or_else(|| host.shared_get::<Preparation>().map(Some))
            .or_else(|| server.shared_get::<Option<Preparation>>())
            .or_else(|| server.shared_get::<Preparation>().map(Some))
            .is_some();
        let selected = if enabled {
            host.shared_get::<Option<Shipment>>()
                .or_else(|| host.shared_get::<Shipment>().map(Some))
                .or_else(|| server.shared_get::<Option<Shipment>>())
                .or_else(|| server.shared_get::<Shipment>().map(Some))
                .unwrap_or_else(|| {
                    // Preparation alone (including explicit withdrawal) cannot
                    // authorize a native movement owner.
                    if preparation_only {
                        return None;
                    }
                    let reference = host
                        .shared_get::<Option<rustok_inventory::InventoryProductAvailabilityRuntime>>()
                        .flatten()?;
                    let events = host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())?;
                    Some(rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                        reference, server.db_clone(), events,
                    ))
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    let host = {
        type Restock = Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("inventory") && registry.contains("product"));
        let selected = if enabled {
            host.shared_get::<Option<Restock>>()
                .or_else(|| host.shared_get::<Restock>().map(Some))
                .or_else(|| server.shared_get::<Option<Restock>>())
                .or_else(|| server.shared_get::<Restock>().map(Some))
                .unwrap_or_else(|| {
                    // Only the host may construct the embedded owner, and only
                    // from the selected Product proof and Events binding.
                    let reference = host
                        .shared_get::<Option<rustok_inventory::InventoryProductAvailabilityRuntime>>()
                        .flatten()?;
                    let events = host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())?;
                    Some(rustok_inventory::return_restock::in_process_return_restock_port(
                        reference, server.db_clone(), events,
                    ))
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]
    let host = {
        use rustok_commerce::graphql_runtime::{
            CommerceFulfillmentCommandRuntime, CommerceOrderReadRuntime,
        };
        use rustok_fulfillment_ports::{
            FulfillmentAdminCommandBinding, FulfillmentAdminCommandPort,
            FulfillmentAdminCommandRuntime, FulfillmentAdminCreateCommandBinding,
            FulfillmentAdminCreateCommandPort, FulfillmentAdminCreateCommandRuntime,
        };
        type Lifecycle = Arc<dyn FulfillmentAdminCommandPort>;
        type Create = Arc<dyn FulfillmentAdminCreateCommandPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("fulfillment"));
        let registry = host
            .shared_get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            .unwrap_or_else(
                rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider,
            );
        let lifecycle = if enabled {
            host.shared_get::<Option<Lifecycle>>()
                .or_else(|| host.shared_get::<FulfillmentAdminCommandBinding>().and_then(|binding| binding.writer()).map(Some))
                .or_else(|| host.shared_get::<Lifecycle>().map(Some))
                .or_else(|| host.shared_get::<FulfillmentAdminCommandRuntime>().map(|runtime| Some(runtime.command_port())))
                .or_else(|| host.shared_get::<CommerceFulfillmentCommandRuntime>().map(|runtime| Some(runtime.lifecycle_command_port())))
                .or_else(|| server.shared_get::<Option<Lifecycle>>())
                .or_else(|| server.shared_get::<Lifecycle>().map(Some))
                .or_else(|| server.shared_get::<FulfillmentAdminCommandRuntime>().map(|runtime| Some(runtime.command_port())))
                .or_else(|| server.shared_get::<CommerceFulfillmentCommandRuntime>().map(|runtime| Some(runtime.lifecycle_command_port())))
                .unwrap_or_else(|| {
                    let reads = host.shared_get::<CommerceOrderReadRuntime>()?;
                    let inventory = rustok_commerce::graphql_runtime::selected_inventory_shipment_from_host(&host);
                    let stock = rustok_commerce::inventory_shipment_stock_port(reads.order_read_port(), inventory);
                    Some(rustok_fulfillment::in_process_fulfillment_admin_command_port_with_shipment_stock(
                        server.db_clone(), registry.clone(), stock,
                    ))
                })
        } else {
            None
        };
        let create = if enabled {
            host.shared_get::<Option<Create>>()
                .or_else(|| {
                    host.shared_get::<FulfillmentAdminCreateCommandBinding>()
                        .and_then(|binding| binding.writer())
                        .map(Some)
                })
                .or_else(|| host.shared_get::<Create>().map(Some))
                .or_else(|| {
                    host.shared_get::<FulfillmentAdminCreateCommandRuntime>()
                        .map(|runtime| Some(runtime.command_port()))
                })
                .or_else(|| {
                    host.shared_get::<CommerceFulfillmentCommandRuntime>()
                        .map(|runtime| Some(runtime.create_command_port()))
                })
                .or_else(|| server.shared_get::<Option<Create>>())
                .or_else(|| server.shared_get::<Create>().map(Some))
                .or_else(|| {
                    server
                        .shared_get::<FulfillmentAdminCreateCommandRuntime>()
                        .map(|runtime| Some(runtime.command_port()))
                })
                .or_else(|| {
                    server
                        .shared_get::<CommerceFulfillmentCommandRuntime>()
                        .map(|runtime| Some(runtime.create_command_port()))
                })
                .unwrap_or_else(|| {
                    Some(
                        rustok_fulfillment::in_process_fulfillment_admin_create_command_port(
                            server.db_clone(),
                            registry,
                        ),
                    )
                })
        } else {
            None
        };
        // The defaults are not cached across distinct Order/Inventory/native selections.
        // Explicit optional withdrawal also replaces any stale combined carrier.
        let runtime = CommerceFulfillmentCommandRuntime::new(
            lifecycle
                .clone()
                .map(FulfillmentAdminCommandRuntime::new)
                .unwrap_or_else(FulfillmentAdminCommandRuntime::unavailable),
            create
                .clone()
                .map(FulfillmentAdminCreateCommandRuntime::new)
                .unwrap_or_else(FulfillmentAdminCreateCommandRuntime::unavailable),
        );
        host.with_shared_value(lifecycle)
            .with_shared_value(create)
            .with_shared_value(runtime)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    let host = {
        type Cancellation = rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
            sea_orm::DatabaseTransaction,
        >;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("inventory") && registry.contains("product"));
        let selected = if enabled {
            host.shared_get::<Option<Cancellation>>()
                .or_else(|| host.shared_get::<Cancellation>().map(Some))
                .or_else(|| server.shared_get::<Option<Cancellation>>())
                .or_else(|| server.shared_get::<Cancellation>().map(Some))
                .unwrap_or_else(|| {
                    let reference = host
                        .shared_get::<Option<rustok_inventory::InventoryProductAvailabilityRuntime>>()
                        .flatten()?;
                    let events = host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())?;
                    Some(rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                        reference, events,
                    ))
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        type Settlement =
            std::sync::Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let selected = if enabled {
            host.shared_get::<Option<Settlement>>()
                .or_else(|| host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
                    .and_then(|binding| binding.checkout_payment_settlement()).map(Some))
                .or_else(|| host.shared_get::<Settlement>().map(Some))
                .or_else(|| server.shared_get::<Option<Settlement>>())
                .or_else(|| server.shared_get::<Settlement>().map(Some))
                .unwrap_or_else(|| {
                    host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())
                        .map(|events| std::sync::Arc::new(
                            rustok_order::InProcessCheckoutOrderPaymentSettlementPort::new_with_runtime(
                                server.db_clone(), events, host.shared_get(),
                            ),
                        ) as Settlement)
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        type Projection = std::sync::Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let selected = if enabled {
            host.shared_get::<Option<Projection>>()
                .or_else(|| {
                    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
                        .and_then(|binding| binding.checkout_order_projection())
                        .map(Some)
                })
                .or_else(|| host.shared_get::<Projection>().map(Some))
                .or_else(|| server.shared_get::<Option<Projection>>())
                .or_else(|| server.shared_get::<Projection>().map(Some))
                .unwrap_or_else(|| {
                    host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .map(|events| {
                            std::sync::Arc::new(
                                rustok_order::InProcessCheckoutOrderProjectionReadPort::new(
                                    server.db_clone(),
                                    events,
                                    host.shared_get(),
                                ),
                            ) as Projection
                        })
                })
        } else {
            None
        };
        #[cfg(feature = "commerce-marketplace-financial")]
        let host = match host.shared_get::<rustok_commerce::MarketplaceFinancialRuntime>() {
            Some(financial) => {
                host.with_shared_value(financial.with_order_projection(selected.clone()))
            }
            None => host,
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        type OrderLifecycle = rustok_order_ports::CheckoutOrderLifecycleBinding;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("order"));
        let selected = if enabled {
            host.shared_get::<Option<OrderLifecycle>>()
                .or_else(|| {
                    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
                        .and_then(|binding| binding.checkout_order_lifecycle())
                        .map(Some)
                })
                .or_else(|| host.shared_get::<OrderLifecycle>().map(Some))
                .or_else(|| server.shared_get::<Option<OrderLifecycle>>())
                .or_else(|| server.shared_get::<OrderLifecycle>().map(Some))
                .unwrap_or_else(|| {
                    host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .map(|events| {
                            rustok_order::in_process_checkout_order_lifecycle_binding(
                                server.db_clone(),
                                events,
                                host.shared_get(),
                            )
                        })
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        type Cancellation = std::sync::Arc<
            dyn rustok_order_ports::OrderCancellationTransactionPort<sea_orm::DatabaseTransaction>,
        >;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("commerce") && registry.contains("order"));
        let selected = if enabled && host.shared_get::<Option<std::sync::Arc<dyn rustok_order_ports::OrderAdminCommandPort>>>().flatten().is_some() && order_bindings.admin_commands().is_none() {
            host.shared_get::<Option<Cancellation>>()
                .or_else(|| host.shared_get::<Cancellation>().map(Some))
                .or_else(|| server.shared_get::<Option<Cancellation>>())
                .or_else(|| server.shared_get::<Cancellation>().map(Some))
                .unwrap_or_else(|| {
                    // An arbitrary selected admin provider does not establish local transaction provenance.
                    if !native_order_admin {
                        return None;
                    }
                    host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .map(|events| {
                            rustok_order::in_process_order_cancellation_transaction_port(
                                server.db_clone(),
                                events,
                                host.shared_get(),
                            )
                        })
                })
        } else {
            None
        };
        host.with_shared_value(selected)
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    let host = {
        type Compensation = std::sync::Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>;
        // The selected Inventory participant joins the Order transaction, not a reconstructed peer.
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("commerce") && registry.contains("order"));
        let port = if enabled {
            host.shared_get::<Option<Compensation>>()
                .or_else(|| host.shared_get::<Compensation>().map(Some))
                .or_else(|| server.shared_get::<Option<Compensation>>())
                .or_else(|| server.shared_get::<Compensation>().map(Some))
                .unwrap_or_else(|| {
                    if !native_order_admin || order_bindings.checkout_order_lifecycle().is_some()
                        || server.shared_get::<rustok_order_ports::OrderCommerceBinding>()
                            .is_some_and(|binding| binding.checkout_order_lifecycle().is_some()) {
                        return None;
                    }
                    let inventory_cancellation = host
                        .shared_get::<Option<rustok_inventory_ports::InventoryCheckoutCancellationNativePort<sea_orm::DatabaseTransaction>>>()
                        .flatten();
                    host.shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())
                        .map(|events| rustok_order::in_process_checkout_order_compensation_with_effect(
                            server.db_clone(), events,
                            rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(inventory_cancellation),
                            host.shared_get(),
                        ))
                })
        } else {
            None
        };
        let host = host.with_shared_value(port.clone());
        match port {
            Some(port) => host.with_shared_value(port),
            None => host,
        }
    };

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    let host = {
        type Checkout = rustok_inventory_ports::InventoryCheckoutPorts;
        type Availability = std::sync::Arc<dyn rustok_inventory_ports::InventoryReservationPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("inventory") && registry.contains("product"));
        let explicit_availability = host
            .shared_get::<Option<Availability>>()
            .or_else(|| host.shared_get::<Availability>().map(Some))
            .or_else(|| server.shared_get::<Option<Availability>>())
            .or_else(|| server.shared_get::<Availability>().map(Some));
        // Select a complete pair only at composition. A host or server's explicit
        // withdrawal is terminal; the owner is not reconstructed on refusal.
        let inventory = if enabled {
            match host
                .shared_get::<Option<Checkout>>()
                .or_else(|| host.shared_get::<Checkout>().map(Some))
                .or_else(|| server.shared_get::<Option<Checkout>>())
                .or_else(|| server.shared_get::<Checkout>().map(Some))
            {
                Some(selected) => selected,
                // An independently selected availability reader (including
                // withdrawal) alone does not select an identity-write owner.
                None if explicit_availability.is_some() => None,
                None => {
                    let events = host
                        .shared_get::<rustok_core::events::TransactionalEventBus>()
                        .or_else(|| {
                            server.shared_get::<rustok_core::events::TransactionalEventBus>()
                        })
                        .ok_or_else(|| {
                            composition_unavailable(
                                "TransactionalEventBus",
                                "InventoryCheckoutPorts",
                            )
                        })?;
                    Some(rustok_inventory::in_process_inventory_checkout_ports(
                        host.shared_get::<rustok_inventory::InventoryProductAvailabilityRuntime>()
                            .unwrap_or_default(),
                        server.db_clone(),
                        events,
                    ))
                }
            }
        } else {
            None
        };
        // Read-only availability may be independently selected. Never overwrite
        // an explicit denial or manufacture a reservation authority from it.
        let availability = if enabled {
            explicit_availability
                .unwrap_or_else(|| inventory.as_ref().map(Checkout::availability_port))
        } else {
            None
        };
        host.with_shared_value(inventory)
            .with_shared_value(availability)
    };

    #[cfg(feature = "mod-region")]
    let host = {
        type Region = std::sync::Arc<dyn rustok_region::RegionReadPort>;
        type RegionTaxPolicy = std::sync::Arc<dyn rustok_region::RegionTaxPolicyReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("region"));
        let selected = enabled
            .then(|| {
                host.shared_get::<Option<Region>>()
                    .or_else(|| host.shared_get::<Region>().map(Some))
                    .or_else(|| server.shared_get::<Option<Region>>())
                    .or_else(|| server.shared_get::<Region>().map(Some))
                    .unwrap_or_else(|| {
                        let port = rustok_region::in_process_region_read_port(server.db_clone());
                        server.shared_insert(port.clone());
                        Some(port)
                    })
            })
            .flatten();
        let policy = enabled
            .then(|| {
                host.shared_get::<Option<RegionTaxPolicy>>()
                    .or_else(|| host.shared_get::<RegionTaxPolicy>().map(Some))
                    .or_else(|| server.shared_get::<Option<RegionTaxPolicy>>())
                    .or_else(|| server.shared_get::<RegionTaxPolicy>().map(Some))
                    .unwrap_or_else(|| {
                        let port = rustok_region::in_process_region_tax_policy_read_port(
                            server.db_clone(),
                        );
                        server.shared_insert(port.clone());
                        Some(port)
                    })
            })
            .flatten();
        // Selection is host-local. Explicit None overrides stale legacy slots.
        // Do not publish a request's custom provider back into the server cache.
        let host = host
            .with_shared_value(selected.clone())
            .with_shared_value(policy.clone());
        let host = match selected {
            Some(port) => host.with_shared_value(port),
            None => host,
        };
        match policy {
            Some(port) => host.with_shared_value(port),
            None => host,
        }
    };

    #[cfg(feature = "mod-pricing")]
    let host = {
        type Pricing = Arc<dyn rustok_pricing_ports::PricingReadPort>;
        // The pure selected Product read binding is authoritative. The runtime
        // may exist for owner composition even when Product is not selected.
        let product = host
            .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
            .flatten()
            .and_then(|_| host.shared_get::<rustok_product::ProductCatalogReadRuntime>())
            .map(rustok_pricing::PricingProductReadBindings::from);
        let pricing_enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| registry.contains("pricing"));
        let product = if pricing_enabled { product } else { None };
        type PricingWrite = Arc<dyn rustok_pricing_ports::PricingWritePort>;
        let read_override = host
            .shared_get::<Pricing>()
            .or_else(|| server.shared_get::<Pricing>());
        let write_override = host
            .shared_get::<PricingWrite>()
            .or_else(|| server.shared_get::<PricingWrite>());
        // Custom read and write owners are independent capabilities. Do not
        // fabricate the other local adapter when a provider was explicitly selected.
        let native = || {
            let product = product.as_ref()?;
            let events = host
                .shared_get::<rustok_core::events::TransactionalEventBus>()
                .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>())?;
            let channel = pricing_channel.clone();
            let selection = match channel.as_ref() {
                Some(runtime) => runtime.active_selection(),
                None => host
                    .shared_get::<Option<Active>>()
                    .unwrap_or_else(|| host.shared_get::<Active>()),
            };
            Some(
                rustok_pricing::PricingService::new_with_product_catalog_read_runtime(
                    server.db_clone(),
                    events,
                    product.clone(),
                )
                .with_channel_runtime(channel)
                .with_channel_selection(selection)
                .with_region_read_port(
                    host.shared_get::<Option<rustok_pricing::PricingRegionReadPort>>()
                        .unwrap_or_else(|| {
                            host.shared_get::<rustok_pricing::PricingRegionReadPort>()
                        }),
                ),
            )
        };
        let has_read_override = read_override.is_some();
        let has_write_override = write_override.is_some();
        let selected = product.as_ref().and_then(|_| {
            read_override.or_else(|| {
                if has_write_override {
                    return None;
                }
                native().map(|service| {
                    Arc::new(rustok_pricing::InProcessPricingReadPort::from_service(
                        service,
                    )) as Pricing
                })
            })
        });
        let selected_write = product.as_ref().and_then(|_| {
            write_override.or_else(|| {
                if has_read_override {
                    return None;
                }
                native().map(|service| {
                    Arc::new(rustok_pricing::InProcessPricingWritePort::from_service(
                        service,
                    )) as PricingWrite
                })
            })
        });
        // Authoritative Option bindings; bare Arcs remain explicit override inputs.
        host.with_shared_value(product)
            .with_shared_value(selected)
            .with_shared_value(selected_write)
    };

    #[cfg(feature = "mod-product_relations")]
    let host = {
        use rustok_product_relations_ports::{ProductRelationsReadPort, ProductRelationsWritePort};
        type Read = Arc<dyn ProductRelationsReadPort>;
        type Write = Arc<dyn ProductRelationsWritePort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| {
                registry.contains("product_relations") && registry.contains("product")
            });
        let read_override = host
            .shared_get::<Read>()
            .or_else(|| server.shared_get::<Read>());
        let write_override = host
            .shared_get::<Write>()
            .or_else(|| server.shared_get::<Write>());
        let custom = read_override.is_some() || write_override.is_some();
        let read = if !enabled {
            None
        } else if custom {
            read_override
        } else {
            let catalog = host
                .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
                .flatten();
            let pricing = host
                .shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
                .flatten();
            Some(
                Arc::new(rustok_product_relations::ProductRelationsReadRuntime::new(
                    server.db_clone(),
                    catalog,
                    pricing,
                )) as Read,
            )
        };
        let write = if !enabled {
            None
        } else if custom {
            write_override
        } else {
            let structural = host
                .shared_get::<Option<Arc<rustok_product::NativeProductStructuralReferencePort>>>()
                .flatten();
            // Receipt replay and existing relation removals are not reinvented by Commerce.
            Some(Arc::new(
                rustok_product_relations::ProductRelationService::new(server.db_clone())
                    .with_product_reference_port(structural),
            ) as Write)
        };
        host.with_shared_value(read).with_shared_value(write)
    };

    #[cfg(feature = "mod-brand")]
    let host = {
        use rustok_brand_ports::{BrandCatalogReadPort, BrandCatalogWritePort};
        type Read = Arc<dyn BrandCatalogReadPort>;
        type Write = Arc<dyn BrandCatalogWritePort>;
        type Reference = Arc<rustok_product::NativeBrandReferenceReadPort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_some_and(|registry| registry.contains("brand") && registry.contains("product"));
        // An explicit slot (including None) wins. Selecting either half
        // suppresses implicit native composition of the other half.
        let read_override = host
            .shared_get::<Option<Read>>()
            .or_else(|| host.shared_get::<Read>().map(Some))
            .or_else(|| server.shared_get::<Option<Read>>())
            .or_else(|| server.shared_get::<Read>().map(Some));
        let write_override = host
            .shared_get::<Option<Write>>()
            .or_else(|| host.shared_get::<Write>().map(Some))
            .or_else(|| server.shared_get::<Option<Write>>())
            .or_else(|| server.shared_get::<Write>().map(Some));
        let custom = read_override.is_some() || write_override.is_some();
        let reference_override = host
            .shared_get::<Option<Reference>>()
            .or_else(|| host.shared_get::<Reference>().map(Some))
            .or_else(|| server.shared_get::<Option<Reference>>())
            .or_else(|| server.shared_get::<Reference>().map(Some));
        // A custom catalog may live elsewhere; borrowing a native local
        // reference transaction is allowed only with an explicit binding.
        let reference = if !enabled {
            None
        } else {
            reference_override.unwrap_or_else(|| {
                if custom {
                    None
                } else {
                    Some(rustok_brand::in_process_brand_reference_port())
                }
            })
        };
        let (read, write) = if !enabled {
            (None, None)
        } else if custom {
            (read_override.flatten(), write_override.flatten())
        } else {
            let logo = host
                .shared_get::<rustok_media_ports::MediaPublicImageProvider>()
                .or_else(|| server.shared_get::<rustok_media_ports::MediaPublicImageProvider>());
            let events = host
                .shared_get::<rustok_core::events::TransactionalEventBus>()
                .or_else(|| server.shared_get::<rustok_core::events::TransactionalEventBus>());
            let read = Some(Arc::new(rustok_brand::BrandService::new(server.db_clone())) as Read);
            let write = events.map(|events| {
                Arc::new(
                    rustok_brand::BrandService::new(server.db_clone())
                        .with_logo_provider(logo)
                        .with_event_bus(events, None),
                ) as Write
            });
            (read, write)
        };
        host.with_shared_value(read)
            .with_shared_value(write)
            .with_shared_value(reference)
    };

    #[cfg(feature = "mod-product_bundles")]
    let host = {
        use rustok_product_bundles_ports::{ProductBundlesReadPort, ProductBundlesWritePort};
        type Read = Arc<dyn ProductBundlesReadPort>;
        type Write = Arc<dyn ProductBundlesWritePort>;
        let enabled = host
            .shared_get::<rustok_core::ModuleRegistry>()
            .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
            .is_none_or(|registry| {
                registry.contains("product_bundles") && registry.contains("product")
            });
        let read_override = host
            .shared_get::<Read>()
            .or_else(|| server.shared_get::<Read>());
        let write_override = host
            .shared_get::<Write>()
            .or_else(|| server.shared_get::<Write>());
        let custom = read_override.is_some() || write_override.is_some();
        let read = if !enabled {
            None
        } else if custom {
            read_override
        } else {
            Some(Arc::new(rustok_product_bundles::BundleService::new(
                server.db_clone(),
            )) as Read)
        };
        let write = if !enabled {
            None
        } else if custom {
            write_override
        } else {
            let structural = host
                .shared_get::<Option<Arc<rustok_product::NativeProductStructuralReferencePort>>>()
                .flatten();
            // Receipt replay and existing bundle removals are not reinvented by Commerce.
            Some(Arc::new(
                rustok_product_bundles::BundleService::new(server.db_clone())
                    .with_product_reference_port(structural),
            ) as Write)
        };
        host.with_shared_value(read).with_shared_value(write)
    };

    #[cfg(feature = "mod-product")]
    let host = {
        let runtime = host
            .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
            .or_else(|| server.shared_get::<rustok_product::ProductCatalogCommandRuntime>())
            .or_else(|| {
                server
                    .shared_get::<rustok_core::events::TransactionalEventBus>()
                    .map(|event_bus| {
                        rustok_product::ProductCatalogCommandRuntime::in_process_with_collaborators(
                            server.db_clone(),
                            event_bus,
                            product_pricing,
                            product_inventory,
                            product_taxonomy,
                        )
                    })
            });
        match runtime {
            Some(runtime) => {
                // Brand is optional. A mounted Product must not silently consult
                // local Brand tables when the owner is not selected.
                let runtime = if runtime.profile()
                    == rustok_product::ProductCatalogCommandProfile::EmbeddedNative
                {
                    type BrandReference = Arc<rustok_product::NativeBrandReferenceReadPort>;
                    let selected: Option<BrandReference> = if host
                        .shared_get::<rustok_core::ModuleRegistry>()
                        .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                        .is_some_and(|registry| registry.contains("brand"))
                    {
                        host.shared_get::<Option<BrandReference>>()
                            .unwrap_or_else(|| {
                                host.shared_get::<BrandReference>()
                                    .or_else(|| server.shared_get::<BrandReference>())
                                    .or_else(|| runtime.brand_reference_port())
                            })
                    } else {
                        None
                    };
                    runtime
                        .with_brand_reference_port(selected)
                        .map_err(|error| {
                            tracing::error!(code = %error.code, "Product Brand reference composition failed");
                            crate::error::Error::Message("cannot compose Product Brand admission".into())
                        })?
                } else {
                    runtime
                };
                let runtime = if runtime.profile()
                    == rustok_product::ProductCatalogCommandProfile::EmbeddedNative
                    && runtime.shipping_profile_port().is_none()
                {
                    let port = host
                        .shared_get::<Arc<dyn rustok_product_ports::ProductShippingProfilePort>>()
                        .or_else(|| {
                            server
                                .shared_get::<Arc<dyn rustok_product_ports::ProductShippingProfilePort>>()
                        });
                    #[cfg(feature = "mod-commerce")]
                    let port = port.or_else(|| {
                        Some(Arc::new(rustok_commerce::ShippingProfileService::new(
                            server.db_clone(),
                        ))
                            as Arc<dyn rustok_product_ports::ProductShippingProfilePort>)
                    });
                    match port.map(|port| runtime.clone().with_shipping_profile_port(port)) {
                        Some(Ok(configured)) => configured,
                        Some(Err(error)) => {
                            tracing::error!(code = %error.code, "Product Shipping Profile admission composition failed");
                            runtime
                        }
                        None => runtime, // first explicit assignment fails closed without capability
                    }
                } else {
                    runtime
                };
                let runtime = compose_product_catalog_media_references(runtime, server, &host);
                server.shared_insert(runtime.clone());
                let selected = host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_none_or(|registry| registry.contains("product"));
                let command = select_product_capability(
                    &host,
                    server,
                    selected,
                    Some(runtime.command_port()),
                );
                let schema =
                    select_product_capability(&host, server, selected, runtime.schema_write_port());
                let maintenance = select_product_capability(
                    &host,
                    server,
                    selected,
                    runtime.media_maintenance_port(),
                );
                host.with_shared_value(runtime)
                    .with_shared_value(command)
                    .with_shared_value(schema)
                    .with_shared_value(maintenance)
            }
            None => {
                let selected = host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_none_or(|registry| registry.contains("product"));
                let capability_0 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>,
                );
                let capability_1 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>,
                );
                let capability_2 = select_product_capability(
                    &host,
                    server,
                    selected,
                    None::<Arc<dyn rustok_product_ports::ProductMediaMaintenancePort>>,
                );
                host.with_shared_value(capability_0)
                    .with_shared_value(capability_1)
                    .with_shared_value(capability_2)
            }
        }
    };

    #[cfg(all(
        feature = "mod-marketplace_listing",
        feature = "mod-marketplace_seller",
        feature = "mod-product"
    ))]
    let host = if host
        .shared_get::<rustok_core::ModuleRegistry>()
        .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
        .is_some_and(|registry| !registry.contains("marketplace_listing"))
    {
        host
    } else {
        let runtime = match host
            .shared_get::<rustok_marketplace_listing_ports::MarketplaceListingRuntime>()
            .or_else(|| {
                server.shared_get::<rustok_marketplace_listing_ports::MarketplaceListingRuntime>()
            }) {
            Some(runtime) => runtime,
            None => {
                let event_bus = require_shared::<rustok_core::events::TransactionalEventBus>(
                    server,
                    "TransactionalEventBus",
                    "MarketplaceListingRuntime",
                )?;
                // Listing receives exactly the Seller authority composed for this host,
                // not a second server-cached provider.
                let seller_enabled = host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_none_or(|registry| registry.contains("marketplace_seller"));
                let seller_reader = seller_enabled.then(|| {
                    host.shared_get::<rustok_marketplace_seller_ports::MarketplaceSellerRuntime>()
                }).flatten().ok_or_else(|| composition_unavailable(
                    "MarketplaceSellerRuntime", "MarketplaceListingRuntime",
                ))?.shared_read_port();
                let product_runtime = if host
                    .shared_get::<rustok_core::ModuleRegistry>()
                    .or_else(|| server.shared_get::<rustok_core::ModuleRegistry>())
                    .is_some_and(|registry| !registry.contains("product"))
                {
                    None
                } else {
                    host.shared_get::<rustok_product::ProductCatalogReadRuntime>()
                };
                let product_reader = product_runtime
                    .as_ref()
                    .and_then(|runtime| runtime.variant_identity_read_port());
                let product_publication_reader = product_runtime
                    .as_ref()
                    .and_then(|runtime| runtime.variant_publication_read_port());
                let ports = Arc::new(
                    rustok_marketplace_listing::MarketplaceListingService::new(
                        server.db_clone(),
                        event_bus,
                        seller_reader,
                        product_reader,
                    )
                    .with_product_publication_reader(product_publication_reader),
                );
                // The synthesized adapter captures selected owner capabilities;
                // do not cache it as an explicit server-wide owner override.
                rustok_marketplace_listing_ports::MarketplaceListingRuntime::new(ports)
            }
        };
        host.with_shared_value(runtime)
    };

    #[cfg(all(feature = "commerce-marketplace-financial", feature = "mod-payment"))]
    let host = {
        let observers = host
            .shared_get::<rustok_payment_ports::PaymentProviderEventObservers>()
            .or_else(|| {
                if host_financial_override {
                    None
                } else {
                    server.shared_get::<rustok_payment_ports::PaymentProviderEventObservers>()
                }
            })
            .or_else(|| {
                let runtime = host.shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()?;
                let observers = runtime.payment_provider_event_observers(server.db_clone());
                if !host_financial_override {
                    server.shared_insert(observers.clone());
                }
                Some(observers)
            });
        if let Some(observers) = observers {
            host.with_shared_value(observers)
        } else {
            host
        }
    };

    Ok(host)
}

#[cfg(all(feature = "mod-commerce", feature = "mod-payment"))]
fn require_host_runtime<T: Clone + Send + Sync + 'static>(
    host: &HostRuntimeContext,
    dependency: &'static str,
    consumer: &'static str,
) -> crate::error::Result<T> {
    host.shared_get::<T>()
        .ok_or_else(|| composition_unavailable(dependency, consumer))
}

/// Reads one boot-owned runtime value that a composite runtime requires.
///
/// A missing dependency is a deployment defect that must surface as a startup
/// error instead of aborting the process from a request path.
#[cfg(all(
    feature = "mod-marketplace_listing",
    feature = "mod-marketplace_seller",
    feature = "mod-product"
))]
fn require_shared<T: Clone + Send + Sync + 'static>(
    server: &ServerRuntimeContext,
    dependency: &'static str,
    consumer: &'static str,
) -> crate::error::Result<T> {
    server
        .shared_get::<T>()
        .ok_or_else(|| composition_unavailable(dependency, consumer))
}

#[cfg_attr(
    not(feature = "mod-commerce"),
    expect(dead_code, reason = "used when commerce composite features are active")
)]
fn composition_unavailable(
    dependency: &'static str,
    consumer: &'static str,
) -> crate::error::Error {
    tracing::error!(
        dependency,
        consumer,
        "required boot-owned commerce runtime is missing"
    );
    crate::error::Error::Message(format!(
        "cannot compose {consumer}: required {dependency} was not initialized"
    ))
}

#[cfg(all(test, feature = "mod-commerce", feature = "mod-order"))]
mod host_event_bus_tests {
    use std::sync::Arc;

    use rustok_outbox::{OutboxTransport, TransactionalEventBus};
    use sea_orm::Database;

    use super::attach_commerce_provider_registries;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[tokio::test]
    async fn composes_order_read_runtime_from_host_event_bus() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let host = rustok_api::HostRuntimeContext::new(db).with_shared_value(event_bus);

        let attached = attach_commerce_provider_registries(host, &server)
            .expect("commerce provider registries must compose for the test");

        assert!(
            attached
                .shared_get::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
                .is_some()
        );
        type Read = Arc<dyn rustok_order_ports::OrderReadPort>;
        let selected = attached.shared_get::<Option<Read>>().flatten().unwrap();
        assert!(
            !server.shared_contains::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
        );
        let chosen = attached
            .shared_get::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
            .unwrap();
        assert!(Arc::ptr_eq(&selected, &chosen.order_read_port()));
        let withheld = attach_commerce_provider_registries(
            attached
                .with_shared_value(selected)
                .with_shared_value(None::<Read>),
            &server,
        )
        .unwrap();
        assert!(withheld.shared_get::<Option<Read>>().unwrap().is_none());
        assert!(
            withheld
                .shared_get::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
                .unwrap()
                .selected_order_read_port()
                .is_none()
        );
    }
}

#[cfg(all(test, feature = "mod-payment", feature = "mod-fulfillment"))]
mod tests {
    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    use std::sync::Arc;

    #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
    use rustok_outbox::{OutboxTransport, TransactionalEventBus};
    use sea_orm::Database;

    use super::attach_commerce_provider_registries;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[tokio::test]
    async fn installs_shared_manual_registries_once() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));

        let first = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()),
            &server,
        )
        .expect("commerce provider registries must compose for the test");
        let second =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .expect("commerce provider registries must compose for the test");

        let first_payment = first
            .shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
            .expect("payment registry should be attached");
        let second_payment = second
            .shared_get::<rustok_payment::providers::PaymentProviderRegistry>()
            .expect("payment registry should be reused");
        assert_eq!(first_payment.descriptors(), second_payment.descriptors());

        let first_fulfillment = first
            .shared_get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            .expect("fulfillment registry should be attached");
        let second_fulfillment = second
            .shared_get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            .expect("fulfillment registry should be reused");
        assert_eq!(
            first_fulfillment.descriptors(),
            second_fulfillment.descriptors()
        );

        #[cfg(all(feature = "mod-commerce", feature = "mod-order"))]
        {
            let first_order = first
                .shared_get::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
                .expect("order read runtime should be attached");
            let second_order = second
                .shared_get::<rustok_commerce::graphql_runtime::CommerceOrderReadRuntime>()
                .expect("order read runtime should be attached");
            assert!(first_order.selected_order_read_port().is_some());
            assert!(second_order.selected_order_read_port().is_some());
            assert!(!Arc::ptr_eq(
                &first_order.order_read_port(),
                &second_order.order_read_port()
            ));

            let first_payment_reads = first
                .shared_get::<rustok_commerce::graphql_runtime::CommercePaymentReadRuntime>()
                .expect("payment read runtime should be attached");
            let second_payment_reads = second
                .shared_get::<rustok_commerce::graphql_runtime::CommercePaymentReadRuntime>()
                .expect("payment read runtime should be reused");
            assert!(first_payment_reads.selected_admin_read_port().is_some());
            assert!(second_payment_reads.selected_admin_read_port().is_some());

            let first_payment_commands = first
                .shared_get::<rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime>()
                .expect("payment command runtime should be attached");
            let second_payment_commands = second
                .shared_get::<rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime>()
                .expect("payment command runtime should be reused");
            assert!(
                first_payment_commands
                    .selected_collection_command_port()
                    .is_some()
            );
            assert!(
                second_payment_commands
                    .selected_collection_command_port()
                    .is_some()
            );

            // Explicit withdrawal defeats the previously composed aggregate and bare slot.
            type Collection = Arc<dyn rustok_payment_ports::PaymentCollectionPort>;
            let selected_refund = second_payment_commands
                .selected_refund_command_port()
                .unwrap();
            let withheld = attach_commerce_provider_registries(
                second
                    .with_shared_value(second_payment_commands.collection_create_or_reuse_port())
                    .with_shared_value(None::<Collection>),
                &server,
            )
            .unwrap();
            let chosen = withheld
                .shared_get::<rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime>()
                .unwrap();
            assert!(chosen.selected_collection_create_or_reuse_port().is_none());
            assert!(Arc::ptr_eq(
                &selected_refund,
                &chosen.selected_refund_command_port().unwrap()
            ));
            type Fence = std::sync::Arc<
                dyn rustok_payment_ports::CheckoutPaymentAdmissionFencePort<
                        sea_orm::DatabaseTransaction,
                    >,
            >;
            type Admission =
                std::sync::Arc<dyn rustok_payment_ports::CheckoutExecutionAdmissionPort>;
            let stored_fence = withheld.shared_get::<Option<Fence>>().flatten().unwrap();
            let stored_admission = withheld
                .shared_get::<Option<Admission>>()
                .flatten()
                .unwrap();
            let withheld_fence = attach_commerce_provider_registries(
                withheld
                    .clone()
                    .with_shared_value(stored_fence)
                    .with_shared_value(None::<Fence>),
                &server,
            )
            .unwrap();
            assert!(
                withheld_fence
                    .shared_get::<Option<Fence>>()
                    .unwrap()
                    .is_none()
            );
            assert!(std::sync::Arc::ptr_eq(
                &withheld_fence
                    .shared_get::<Option<Admission>>()
                    .flatten()
                    .unwrap(),
                &stored_admission
            ));

            type Execution = Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>;
            type Compensation = Arc<dyn rustok_payment_ports::CheckoutPaymentCompensationPort>;
            let execution = withheld
                .shared_get::<Option<Execution>>()
                .flatten()
                .unwrap();
            let compensation = withheld
                .shared_get::<Option<Compensation>>()
                .flatten()
                .unwrap();
            let disabled = attach_commerce_provider_registries(
                withheld
                    .with_shared_value(execution)
                    .with_shared_value(None::<Execution>),
                &server,
            )
            .unwrap();
            assert!(
                disabled
                    .shared_get::<Option<Execution>>()
                    .unwrap()
                    .is_none()
            );
            assert!(Arc::ptr_eq(
                &disabled
                    .shared_get::<Option<Compensation>>()
                    .flatten()
                    .unwrap(),
                &compensation
            ));
        }
    }
}

#[cfg(all(test, feature = "mod-product"))]
mod product_catalog_read_port_tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use rustok_api::{PortContext, PortError};
    use rustok_outbox::{OutboxTransport, TransactionalEventBus};
    use sea_orm::Database;

    use super::attach_commerce_provider_registries;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    struct ExternalProductCatalogReadPort;

    #[async_trait]
    impl rustok_product::ProductCatalogReadPort for ExternalProductCatalogReadPort {
        async fn read_product_projection(
            &self,
            _context: PortContext,
            _request: rustok_product::ProductProjectionRequest,
        ) -> Result<rustok_product::dto::ProductResponse, PortError> {
            Err(PortError::unavailable(
                "external.test",
                "external test provider",
            ))
        }

        async fn read_variant_product_projection(
            &self,
            _context: PortContext,
            _request: rustok_product::VariantProductProjectionRequest,
        ) -> Result<rustok_product::dto::ProductResponse, PortError> {
            Err(PortError::unavailable(
                "external.test",
                "external test provider",
            ))
        }

        async fn list_published_products(
            &self,
            _context: PortContext,
            _request: rustok_product::PublishedProductsRequest,
        ) -> Result<rustok_product::StorefrontProductList, PortError> {
            Err(PortError::unavailable(
                "external.test",
                "external test provider",
            ))
        }
    }

    #[tokio::test]
    async fn attaches_product_catalog_read_port_for_ai_runtime() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory database");
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));

        let host =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .expect("commerce provider registries must compose for the test");
        assert!(
            host.shared_get::<rustok_product::ProductCatalogReadRuntime>()
                .is_some()
        );
        assert!(
            host.shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                .is_some()
        );
        let native = host
            .shared_get::<rustok_product::ProductCatalogReadRuntime>()
            .unwrap();
        let structural = host
            .shared_get::<Option<Arc<rustok_product::NativeProductStructuralReferencePort>>>()
            .flatten()
            .unwrap();
        assert!(Arc::ptr_eq(
            &structural,
            &native.structural_reference_port().unwrap()
        ));
        let schema = host
            .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>>()
            .flatten()
            .expect("selected schema port");
        assert!(Arc::ptr_eq(&schema, &native.schema_read_port().unwrap()));
        let owner = host
            .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
            .unwrap();
        let command = host
            .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()
            .flatten()
            .unwrap();
        let write = host
            .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>>()
            .flatten()
            .unwrap();
        let maintenance = host
            .shared_get::<Option<Arc<dyn rustok_product_ports::ProductMediaMaintenancePort>>>()
            .flatten()
            .unwrap();
        assert!(Arc::ptr_eq(&command, &owner.command_port()));
        assert!(Arc::ptr_eq(&write, &owner.schema_write_port().unwrap()));
        assert!(Arc::ptr_eq(
            &maintenance,
            &owner.media_maintenance_port().unwrap()
        ));

        #[cfg(feature = "mod-pricing")]
        {
            let bindings = host
                .shared_get::<Option<rustok_pricing::PricingProductReadBindings>>()
                .flatten()
                .expect("selected Pricing Product bindings");
            assert!(Arc::ptr_eq(&bindings.read_port(), &native.read_port()));
        }
    }

    #[cfg(feature = "mod-brand")]
    #[tokio::test]
    async fn selected_brand_reference_is_preserved_and_unselected_brand_is_cleared() {
        use rustok_core::ModuleRegistry;
        type BrandReference = Arc<rustok_product::NativeBrandReferenceReadPort>;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let registry = ModuleRegistry::new()
            .register(rustok_product::ProductModule)
            .register(rustok_brand::BrandModule);
        let selected: BrandReference = rustok_brand::in_process_brand_reference_port();
        let attached = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone())
                .with_shared_value(registry)
                .with_shared_value(selected.clone()),
            &server,
        )
        .unwrap();
        let runtime = attached
            .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
            .unwrap();
        assert!(Arc::ptr_eq(
            &selected,
            &runtime.brand_reference_port().unwrap()
        ));

        // An explicitly selected catalog capability does not imply that a
        // native Product command may consult the local Brand tables.
        type Read = Arc<dyn rustok_brand_ports::BrandCatalogReadPort>;
        type Write = Arc<dyn rustok_brand_ports::BrandCatalogWritePort>;
        let read: Read = Arc::new(rustok_brand::BrandService::new(db.clone()));
        let registry = ModuleRegistry::new()
            .register(rustok_product::ProductModule)
            .register(rustok_brand::BrandModule);
        let custom = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone())
                .with_shared_value(registry)
                .with_shared_value(Some(read.clone()))
                .with_shared_value(None::<Write>),
            &server,
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            &read,
            &custom.shared_get::<Option<Read>>().flatten().unwrap()
        ));
        assert!(
            custom
                .shared_get::<Option<Write>>()
                .is_some_and(|slot| slot.is_none())
        );
        assert!(
            custom
                .shared_get::<Option<BrandReference>>()
                .is_some_and(|slot| slot.is_none())
        );
        assert!(
            custom
                .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                .unwrap()
                .brand_reference_port()
                .is_none()
        );

        // A cached Product runtime must not retain a Brand capability after deselection.
        let registry = ModuleRegistry::new().register(rustok_product::ProductModule);
        let attached = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db).with_shared_value(registry),
            &server,
        )
        .unwrap();
        assert!(
            attached
                .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                .unwrap()
                .brand_reference_port()
                .is_none()
        );
    }

    #[tokio::test]
    async fn uses_host_selected_product_taxonomy_factory_before_server_default() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use rustok_product::ports::{ProductTaxonomyPortFactory, SharedProductTaxonomyPort};

        static CALLS: AtomicUsize = AtomicUsize::new(0);

        fn selected_factory(db: sea_orm::DatabaseConnection) -> SharedProductTaxonomyPort {
            CALLS.fetch_add(1, Ordering::Relaxed);
            rustok_distribution::in_process_product_taxonomy_port(db)
        }

        fn server_factory(_: sea_orm::DatabaseConnection) -> SharedProductTaxonomyPort {
            panic!("the selected host factory must take precedence");
        }

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(ProductTaxonomyPortFactory(server_factory));
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(ProductTaxonomyPortFactory(selected_factory));

        let attached = attach_commerce_provider_registries(host, &server).unwrap();

        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        assert!(
            attached
                .shared_get::<rustok_product::ProductCatalogReadRuntime>()
                .is_some()
        );
        assert!(
            attached
                .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                .is_some()
        );
    }

    #[cfg(all(
        feature = "mod-commerce",
        feature = "mod-pricing",
        feature = "mod-region"
    ))]
    #[tokio::test]
    async fn synthesized_pricing_binding_is_not_cached_across_region_selections() {
        type Pricing = Arc<dyn rustok_pricing_ports::PricingReadPort>;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let first = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()),
            &server,
        )
        .unwrap();
        let first_pricing = first.shared_get::<Option<Pricing>>().flatten().unwrap();
        assert!(
            first.shared_get::<Pricing>().is_none(),
            "the legacy bare Arc is only an explicit input"
        );

        assert!(
            server.shared_get::<Pricing>().is_none(),
            "host-composed readers must not become a server-global fallback"
        );
        let region = rustok_region::in_process_region_read_port(
            Database::connect("sqlite::memory:").await.unwrap(),
        );
        let second = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(region.clone()),
            &server,
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            &second
                .shared_get::<rustok_pricing::PricingRegionReadPort>()
                .unwrap(),
            &region
        ));
        assert!(!Arc::ptr_eq(
            &first_pricing,
            &second.shared_get::<Option<Pricing>>().flatten().unwrap()
        ));
        let disabled = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone())
                .with_shared_value(region.clone())
                .with_shared_value::<Option<rustok_pricing::PricingRegionReadPort>>(None),
            &server,
        )
        .unwrap();
        assert!(matches!(
            disabled.shared_get::<Option<rustok_pricing::PricingRegionReadPort>>(),
            Some(None)
        ));
        assert!(!Arc::ptr_eq(
            &first_pricing,
            &disabled.shared_get::<Option<Pricing>>().flatten().unwrap()
        ));
        // An explicitly supplied Pricing provider remains authoritative.
        server.shared_insert(first_pricing.clone());
        let third =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .unwrap();
        assert!(Arc::ptr_eq(
            &third.shared_get::<Option<Pricing>>().flatten().unwrap(),
            &first_pricing
        ));
    }

    #[cfg(feature = "mod-product")]
    #[tokio::test]
    async fn independently_selected_product_read_is_not_overwritten_by_native_catalog() {
        type Read = Arc<dyn rustok_product_ports::ProductCatalogReadPort>;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let reader: Read = Arc::new(ExternalProductCatalogReadPort);
        let host =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(reader.clone());
        let attached = attach_commerce_provider_registries(host, &server).unwrap();
        let selected = attached.shared_get::<Option<Read>>().flatten().unwrap();
        assert!(Arc::ptr_eq(&reader, &selected));
        #[cfg(feature = "mod-inventory")]
        assert!(
            !attached
                .shared_get::<rustok_inventory::InventoryProductAvailabilityRuntime>()
                .unwrap()
                .has_native_reference()
        );
        server.shared_insert(reader.clone());
        let host = rustok_api::HostRuntimeContext::new(db.clone());
        let attached = attach_commerce_provider_registries(host, &server).unwrap();
        assert!(Arc::ptr_eq(
            &reader,
            &attached.shared_get::<Option<Read>>().flatten().unwrap()
        ));
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(reader.clone())
            .with_shared_value(None::<Read>);
        let attached = attach_commerce_provider_registries(host, &server).unwrap();
        assert!(attached.shared_get::<Option<Read>>().unwrap().is_none());
        #[cfg(feature = "mod-inventory")]
        assert!(
            !attached
                .shared_get::<rustok_inventory::InventoryProductAvailabilityRuntime>()
                .unwrap()
                .has_native_reference()
        );
        assert!(
            super::select_product_capability(&attached, &server, false, Some(reader)).is_none()
        );
    }

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    #[tokio::test]
    async fn checkout_cancellation_binding_is_selected_and_withdrawn_at_host_composition() {
        type Cancellation = rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
            sea_orm::DatabaseTransaction,
        >;
        type Reference = rustok_inventory::InventoryProductAvailabilityRuntime;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        server.shared_insert(events.clone());
        let cancellation =
            rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                Reference::default(),
                events,
            );
        let base =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(cancellation.clone());
        let attached = attach_commerce_provider_registries(base.clone(), &server).unwrap();
        assert!(Arc::ptr_eq(
            &attached
                .shared_get::<Option<Cancellation>>()
                .flatten()
                .unwrap(),
            &cancellation
        ));
        let withheld = attach_commerce_provider_registries(
            base.clone().with_shared_value(None::<Cancellation>),
            &server,
        )
        .unwrap();
        assert!(
            withheld
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_none()
        );
        let disabled = attach_commerce_provider_registries(
            base.with_shared_value(rustok_core::ModuleRegistry::new()),
            &server,
        )
        .unwrap();
        assert!(
            disabled
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_none()
        );
        let no_reference = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(None::<Reference>),
            &server,
        )
        .unwrap();
        assert!(
            no_reference
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_none()
        );
        let native_default =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .unwrap();
        assert!(
            native_default
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_some()
        );
    }

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    #[tokio::test]
    async fn shipment_transaction_binding_is_selected_and_withdrawn_at_host_composition() {
        type Shipment =
            rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>;
        type Reference = rustok_inventory::InventoryProductAvailabilityRuntime;
        type Preparation = Arc<dyn rustok_inventory_ports::InventoryShipmentPreparationPort>;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        server.shared_insert(events.clone());
        let shipment = rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
            Reference::default(),
            db.clone(),
            events.clone(),
        );
        let base =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(shipment.clone());
        let attached = attach_commerce_provider_registries(base.clone(), &server).unwrap();
        assert!(Arc::ptr_eq(
            &attached.shared_get::<Option<Shipment>>().flatten().unwrap(),
            &shipment
        ));
        let withheld = attach_commerce_provider_registries(
            base.clone().with_shared_value(None::<Shipment>),
            &server,
        )
        .unwrap();
        assert!(withheld.shared_get::<Option<Shipment>>().unwrap().is_none());
        let disabled = attach_commerce_provider_registries(
            base.with_shared_value(rustok_core::ModuleRegistry::new()),
            &server,
        )
        .unwrap();
        assert!(disabled.shared_get::<Option<Shipment>>().unwrap().is_none());
        let preparation: Preparation = Arc::new(
            rustok_inventory::shipment_stock::InventoryShipmentRuntime::in_process(
                Reference::default(),
                db.clone(),
                events,
            ),
        );
        let preparation_only = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(preparation.clone()),
            &server,
        )
        .unwrap();
        assert!(
            preparation_only
                .shared_get::<Option<Shipment>>()
                .unwrap()
                .is_none()
        );
        let no_reference = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(None::<Reference>),
            &server,
        )
        .unwrap();
        assert!(
            no_reference
                .shared_get::<Option<Shipment>>()
                .unwrap()
                .is_none()
        );
        let native_default =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .unwrap();
        assert!(
            native_default
                .shared_get::<Option<Shipment>>()
                .unwrap()
                .is_some()
        );
    }

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    #[tokio::test]
    async fn return_restock_binding_is_selected_and_withdrawn_at_host_composition() {
        type Restock = Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>;
        type Reference = rustok_inventory::InventoryProductAvailabilityRuntime;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        server.shared_insert(events.clone());
        let restock = rustok_inventory::return_restock::in_process_return_restock_port(
            Reference::default(),
            db.clone(),
            events,
        );
        let base =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(restock.clone());
        let selected = attach_commerce_provider_registries(base.clone(), &server).unwrap();
        assert!(Arc::ptr_eq(
            &selected.shared_get::<Option<Restock>>().flatten().unwrap(),
            &restock,
        ));
        let withheld = attach_commerce_provider_registries(
            base.clone().with_shared_value(None::<Restock>),
            &server,
        )
        .unwrap();
        assert!(withheld.shared_get::<Option<Restock>>().unwrap().is_none());
        let disabled = attach_commerce_provider_registries(
            base.with_shared_value(rustok_core::ModuleRegistry::new()),
            &server,
        )
        .unwrap();
        assert!(disabled.shared_get::<Option<Restock>>().unwrap().is_none());
        let no_reference = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(None::<Reference>),
            &server,
        )
        .unwrap();
        assert!(
            no_reference
                .shared_get::<Option<Restock>>()
                .unwrap()
                .is_none()
        );
        let native_default =
            attach_commerce_provider_registries(rustok_api::HostRuntimeContext::new(db), &server)
                .unwrap();
        assert!(
            native_default
                .shared_get::<Option<Restock>>()
                .unwrap()
                .is_some()
        );
    }

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    #[tokio::test]
    async fn checkout_inventory_binding_is_withdrawn_without_synthesizing_legacy_owner() {
        use rustok_inventory_ports::{InventoryCheckoutPorts, InventoryReservationPort};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        server.shared_insert(events.clone());
        let inventory = rustok_inventory::in_process_inventory_checkout_ports(
            rustok_inventory::InventoryProductAvailabilityRuntime::default(),
            db.clone(),
            events,
        );
        let base = rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(inventory.clone())
            .with_shared_value(Some(inventory.clone()));
        let selected = attach_commerce_provider_registries(base.clone(), &server).unwrap();
        let pair = selected
            .shared_get::<Option<InventoryCheckoutPorts>>()
            .flatten()
            .unwrap();
        assert!(Arc::ptr_eq(
            &pair.reservation_port(),
            &inventory.reservation_port()
        ));
        assert!(Arc::ptr_eq(
            &pair.availability_port(),
            &inventory.availability_port()
        ));
        let withheld = attach_commerce_provider_registries(
            base.clone()
                .with_shared_value(None::<InventoryCheckoutPorts>),
            &server,
        )
        .unwrap();
        assert!(
            withheld
                .shared_get::<Option<InventoryCheckoutPorts>>()
                .flatten()
                .is_none()
        );
        assert!(
            withheld
                .shared_get::<Option<Arc<dyn InventoryReservationPort>>>()
                .flatten()
                .is_none()
        );
        let read_only = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone())
                .with_shared_value(Some(inventory.availability_port())),
            &server,
        )
        .unwrap();
        assert!(
            read_only
                .shared_get::<Option<InventoryCheckoutPorts>>()
                .flatten()
                .is_none()
        );
        assert!(Arc::ptr_eq(
            &read_only
                .shared_get::<Option<Arc<dyn InventoryReservationPort>>>()
                .flatten()
                .unwrap(),
            &inventory.availability_port(),
        ));
        let disabled = attach_commerce_provider_registries(
            base.with_shared_value(rustok_core::ModuleRegistry::new()),
            &server,
        )
        .unwrap();
        assert!(
            disabled
                .shared_get::<Option<InventoryCheckoutPorts>>()
                .flatten()
                .is_none()
        );
        assert!(
            disabled
                .shared_get::<Option<Arc<dyn InventoryReservationPort>>>()
                .flatten()
                .is_none()
        );
    }

    #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
    #[tokio::test]
    async fn synthesized_inventory_availability_is_not_cached_across_product_selections() {
        type Inventory = Arc<dyn rustok_inventory_ports::InventoryReservationPort>;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let first = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db.clone()),
            &server,
        )
        .unwrap();
        let first = first.shared_get::<Option<Inventory>>().flatten().unwrap();
        assert!(
            server
                .shared_get::<rustok_inventory_ports::InventoryCheckoutPorts>()
                .is_none()
        );
        let external = rustok_product::ProductCatalogReadRuntime::external(Arc::new(
            ExternalProductCatalogReadPort,
        ));
        let second = attach_commerce_provider_registries(
            rustok_api::HostRuntimeContext::new(db).with_shared_value(external),
            &server,
        )
        .unwrap();
        let second = second.shared_get::<Option<Inventory>>().flatten().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    async fn preserves_host_selected_external_product_catalog_runtime() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory database");
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db.clone(),
        ))));
        let external = rustok_product::ProductCatalogReadRuntime::external(Arc::new(
            ExternalProductCatalogReadPort,
        ));
        let host = rustok_api::HostRuntimeContext::new(db).with_shared_value(external);

        let attached = attach_commerce_provider_registries(host, &server)
            .expect("commerce provider registries must compose for the test");
        let runtime = attached
            .shared_get::<rustok_product::ProductCatalogReadRuntime>()
            .expect("external product runtime should remain attached");
        assert_eq!(
            runtime.profile(),
            rustok_product::ProductCatalogReadProfile::External
        );
        type ReadPort = Arc<dyn rustok_product_ports::ProductCatalogReadPort>;
        let selected = attached
            .shared_get::<Option<ReadPort>>()
            .flatten()
            .expect("pure Product read binding must be present");
        assert!(Arc::ptr_eq(&selected, &runtime.read_port()));
        assert!(
            attached
                .shared_get::<Option<Arc<rustok_product::NativeProductStructuralReferencePort>>>()
                .flatten()
                .is_none(),
            "external Product owner must not inherit the native transaction proof"
        );
        assert!(
            attached
                .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>>()
                .flatten()
                .is_none()
        );
        #[cfg(feature = "mod-pricing")]
        {
            let bindings = attached
                .shared_get::<Option<rustok_pricing::PricingProductReadBindings>>()
                .flatten()
                .unwrap();
            assert!(Arc::ptr_eq(&bindings.read_port(), &selected));
            assert_eq!(
                bindings.profile(),
                rustok_product_ports::ProductCatalogReadProfile::External
            );
        }
        #[cfg(feature = "mod-pricing")]
        let attached = {
            // The bare legacy input remains present after deselection; the
            // authoritative optional output must still be None.
            let pricing = attached
                .shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
                .flatten()
                .unwrap();
            attached.with_shared_value(pricing)
        };
        let without_product = attached.with_shared_value(rustok_core::ModuleRegistry::new());
        let deselected = attach_commerce_provider_registries(without_product, &server).unwrap();
        assert!(
            deselected
                .shared_get::<Option<ReadPort>>()
                .flatten()
                .is_none()
        );
        #[cfg(feature = "mod-pricing")]
        {
            assert!(
                deselected
                    .shared_get::<Option<rustok_pricing::PricingProductReadBindings>>()
                    .flatten()
                    .is_none()
            );
            assert!(
                deselected
                    .shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
                    .flatten()
                    .is_none()
            );
        }
        #[cfg(all(feature = "mod-commerce", feature = "mod-inventory"))]
        assert!(
            deselected
                .shared_get::<Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>>>()
                .flatten()
                .is_none()
        );
    }
}

/// Installs the Media read/write pair inside the Product owner. Missing providers
/// fail closed for new image relations; an external owner enforces its own policy.
#[cfg(all(feature = "mod-product", feature = "mod-media"))]
fn compose_product_catalog_media_references(
    runtime: rustok_product::ProductCatalogCommandRuntime,
    server: &ServerRuntimeContext,
    host: &HostRuntimeContext,
) -> rustok_product::ProductCatalogCommandRuntime {
    crate::services::product_media_reference::compose_product_media_references(
        runtime, server, host,
    )
}

/// Keeps Product command composition unchanged when the Media module is not part of the deployment.
#[cfg(all(feature = "mod-product", not(feature = "mod-media")))]
fn compose_product_catalog_media_references(
    runtime: rustok_product::ProductCatalogCommandRuntime,
    _server: &ServerRuntimeContext,
    _host: &HostRuntimeContext,
) -> rustok_product::ProductCatalogCommandRuntime {
    tracing::debug!(
        policy = runtime.media_reference_policy().as_str(),
        "Media module is not composed; adding Product images fails closed"
    );
    runtime
}

#[cfg(all(
    test,
    feature = "mod-commerce",
    feature = "mod-order",
    feature = "mod-payment"
))]
mod native_order_payment_bindings_tests {
    use super::*;
    use rustok_api::{PortContext, PortError};
    use rustok_core::ModuleRuntimeExtensions;
    use rustok_order_ports::{
        CancelOrderRequest, DeliverOrderRequest, MarkOrderPaidRequest, OrderAdminCommandPort,
        OrderCommerceBinding, OrderResponse, ShipOrderRequest,
    };
    use rustok_payment_ports::{
        PaymentCartReadPort, PaymentCollectionResponse, PaymentCommerceBinding,
        ReusablePaymentCollectionByCartRequest,
    };
    use std::sync::Arc;

    struct ExternalPorts;

    #[async_trait::async_trait]
    impl PaymentCartReadPort for ExternalPorts {
        async fn find_reusable_collection_by_cart(
            &self,
            _: PortContext,
            _: ReusablePaymentCollectionByCartRequest,
        ) -> std::result::Result<Option<PaymentCollectionResponse>, PortError> {
            Err(PortError::unavailable(
                "test.external_payment",
                "unavailable",
            ))
        }
    }

    #[async_trait::async_trait]
    impl OrderAdminCommandPort for ExternalPorts {
        async fn mark_paid(
            &self,
            _: PortContext,
            _: MarkOrderPaidRequest,
        ) -> std::result::Result<OrderResponse, PortError> {
            unreachable!("registration does not execute commands")
        }
        async fn ship(
            &self,
            _: PortContext,
            _: ShipOrderRequest,
        ) -> std::result::Result<OrderResponse, PortError> {
            unreachable!("registration does not execute commands")
        }
        async fn deliver(
            &self,
            _: PortContext,
            _: DeliverOrderRequest,
        ) -> std::result::Result<OrderResponse, PortError> {
            unreachable!("registration does not execute commands")
        }
        async fn cancel(
            &self,
            _: PortContext,
            _: CancelOrderRequest,
        ) -> std::result::Result<OrderResponse, PortError> {
            unreachable!("registration does not execute commands")
        }
    }

    #[tokio::test]
    async fn order_cancellation_transaction_is_selected_and_withdrawn_at_host_composition() {
        type Compensation = Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>;
        type Cancellation = Arc<
            dyn rustok_order_ports::OrderCancellationTransactionPort<sea_orm::DatabaseTransaction>,
        >;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        ));
        server.shared_insert(events.clone());
        let default =
            attach_commerce_provider_registries(HostRuntimeContext::new(db.clone()), &server)
                .unwrap();
        assert!(
            default
                .shared_get::<Option<Cancellation>>()
                .flatten()
                .is_some()
        );
        assert!(
            default
                .shared_get::<Option<Compensation>>()
                .flatten()
                .is_some()
        );
        let compensation: Compensation = rustok_order::in_process_checkout_order_compensation_port(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let port: Cancellation = rustok_order::in_process_order_cancellation_transaction_port(
            db.clone(),
            events,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let selected = attach_commerce_provider_registries(
            HostRuntimeContext::new(db.clone())
                .with_shared_value(port.clone())
                .with_shared_value(compensation.clone()),
            &server,
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            &port,
            &selected
                .shared_get::<Option<Cancellation>>()
                .flatten()
                .unwrap()
        ));
        assert!(Arc::ptr_eq(
            &compensation,
            &selected
                .shared_get::<Option<Compensation>>()
                .flatten()
                .unwrap()
        ));
        let withheld = attach_commerce_provider_registries(
            HostRuntimeContext::new(db.clone())
                .with_shared_value(port)
                .with_shared_value(None::<Cancellation>)
                .with_shared_value(compensation)
                .with_shared_value(None::<Compensation>),
            &server,
        )
        .unwrap();
        assert!(
            withheld
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_none()
        );
        assert!(
            withheld
                .shared_get::<Option<Compensation>>()
                .unwrap()
                .is_none()
        );
        let mut binding = OrderCommerceBinding::default();
        binding
            .register_admin_commands(Arc::new(ExternalPorts))
            .unwrap();
        let external = attach_commerce_provider_registries(
            HostRuntimeContext::new(db).with_shared_value(binding),
            &server,
        )
        .unwrap();
        assert!(
            external
                .shared_get::<Option<Cancellation>>()
                .unwrap()
                .is_none()
        );
        assert!(
            external
                .shared_get::<Option<Compensation>>()
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn checkout_order_settlement_is_selected_and_withdrawn_at_host_composition() {
        type Settlement = Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        ));
        server.shared_insert(events.clone());
        let port: Settlement = rustok_order::in_process_checkout_order_payment_settlement_port(
            db.clone(),
            events,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let selected_default =
            attach_commerce_provider_registries(HostRuntimeContext::new(db.clone()), &server)
                .unwrap();
        assert!(
            selected_default
                .shared_get::<Option<Settlement>>()
                .flatten()
                .is_some()
        );
        let mut binding = OrderCommerceBinding::default();
        binding
            .register_checkout_payment_settlement(port.clone())
            .unwrap();
        let selected = attach_commerce_provider_registries(
            HostRuntimeContext::new(db.clone()).with_shared_value(binding.clone()),
            &server,
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            &port,
            &selected
                .shared_get::<Option<Settlement>>()
                .flatten()
                .unwrap()
        ));
        let withheld = attach_commerce_provider_registries(
            HostRuntimeContext::new(db)
                .with_shared_value(binding)
                .with_shared_value(port)
                .with_shared_value(None::<Settlement>),
            &server,
        )
        .unwrap();
        assert!(
            withheld
                .shared_get::<Option<Settlement>>()
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn public_order_and_payment_bindings_override_cached_runtime_slots() {
        use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
        use rustok_core::events::TransactionalEventBus;
        use rustok_order_ports::{
            OrderAdminCommandRuntime, OrderPostOrderCommandPort, OrderPostOrderCommandRuntime,
        };

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let server = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        let events =
            TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
        server.shared_insert(events.clone());
        let cached = attach_commerce_provider_registries(
            HostRuntimeContext::new(db).with_shared_value(events),
            &server,
        )
        .unwrap();
        assert!(
            cached
                .shared_get::<OrderAdminCommandRuntime>()
                .unwrap()
                .selected_command_port()
                .is_some()
        );
        let sibling = cached
            .shared_get::<CommercePaymentReadRuntime>()
            .unwrap()
            .admin_read_port();

        let order: Arc<dyn OrderAdminCommandPort> = Arc::new(ExternalPorts);
        let payment: Arc<dyn PaymentCartReadPort> = Arc::new(ExternalPorts);
        let post = rustok_order::in_process_order_post_order_command_port(
            cached.db_clone(),
            server.shared_get::<TransactionalEventBus>().unwrap(),
        );
        let mut extensions = ModuleRuntimeExtensions::default();
        let order_binding = extensions.get_or_insert_with(OrderCommerceBinding::default);
        order_binding
            .register_admin_commands(order.clone())
            .unwrap();
        assert!(
            order_binding
                .register_admin_commands(Arc::new(ExternalPorts))
                .is_err()
        );
        order_binding
            .register_post_order_commands(post.clone())
            .unwrap();
        let payment_binding = extensions.get_or_insert_with(PaymentCommerceBinding::default);
        payment_binding.register_cart_read(payment.clone()).unwrap();
        assert!(
            payment_binding
                .register_cart_read(Arc::new(ExternalPorts))
                .is_err()
        );

        let selected = attach_commerce_provider_registries(
            extensions.apply_to_host_runtime(
                HostRuntimeContext::new(cached.db_clone())
                    .with_shared_value(cached.shared_get::<CommercePaymentReadRuntime>().unwrap())
                    .with_shared_value(cached.shared_get::<OrderAdminCommandRuntime>().unwrap())
                    .with_shared_value(
                        cached.shared_get::<OrderPostOrderCommandRuntime>().unwrap(),
                    ),
            ),
            &server,
        )
        .unwrap();
        let order_runtime = selected.shared_get::<OrderAdminCommandRuntime>().unwrap();
        assert!(Arc::ptr_eq(&order, &order_runtime.command_port()));
        assert!(Arc::ptr_eq(
            &post,
            &selected
                .shared_get::<OrderPostOrderCommandRuntime>()
                .unwrap()
                .command_port()
        ));
        let withdrawn = attach_commerce_provider_registries(
            selected
                .clone()
                .with_shared_value(None::<Arc<dyn OrderAdminCommandPort>>)
                .with_shared_value(None::<Arc<dyn OrderPostOrderCommandPort>>)
                .with_shared_value(None::<Arc<dyn PaymentCartReadPort>>),
            &server,
        )
        .unwrap();
        assert!(
            withdrawn
                .shared_get::<OrderAdminCommandRuntime>()
                .unwrap()
                .selected_command_port()
                .is_none()
        );
        assert!(
            withdrawn
                .shared_get::<Option<
                    Arc<
                        dyn rustok_order_ports::OrderCancellationTransactionPort<
                                sea_orm::DatabaseTransaction,
                            >,
                    >,
                >>()
                .flatten()
                .is_none()
        );

        assert!(
            withdrawn
                .shared_get::<OrderPostOrderCommandRuntime>()
                .unwrap()
                .selected_command_port()
                .is_none()
        );
        let withdrawn_payment = withdrawn
            .shared_get::<CommercePaymentReadRuntime>()
            .unwrap();
        assert!(withdrawn_payment.selected_cart_read_port().is_none());
        assert!(Arc::ptr_eq(&sibling, &withdrawn_payment.admin_read_port()));
        let payment_runtime = selected.shared_get::<CommercePaymentReadRuntime>().unwrap();
        assert!(Arc::ptr_eq(&payment, &payment_runtime.cart_read_port()));
        assert!(Arc::ptr_eq(&sibling, &payment_runtime.admin_read_port()));
    }
}
