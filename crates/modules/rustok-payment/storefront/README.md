# rustok-payment-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Module-owned storefront UI package for `rustok-payment`.

## Purpose

- Own storefront payment collection presentation and handoff copy.
- Keep payment display policy outside umbrella `rustok-commerce`.
- Provide Leptos adapters that can later be reused/replaced by Dioxus-facing adapters through the same payment-owned core contract.
- Ship package-owned `storefront/locales/en.ftl` and `storefront/locales/ru.ftl` bundles declared through `[provides.storefront_ui.i18n]`.
- Resolve manifest-entry copy from the host-provided `UiRouteContext.locale`; do not negotiate locale inside the package.

## Entry points

- `src/core.rs` — Leptos-free payment collection card view-model, fallback policy, and action-label policy.
- `src/transport.rs` — framework-free payment collection create/reuse request DTO, command metadata, and normalization facade used by host orchestration during the compatibility window.
- `src/transport/native_server_adapter/server_functions.rs` — native payment collection/refund server-function adapter backed by `HostRuntimeContext` DB/event-bus handles; it has no host-framework runtime or framework-specific outbox adapter dependency.
- `src/ui/leptos.rs` — Leptos render adapter for payment collection handoff; action components emit payment-owned request DTOs instead of raw cart ids.

## Interactions

`rustok-commerce-storefront` may temporarily pass checkout-orchestration payment collection snapshots into this package and execute the async native/GraphQL orchestration callback, but presentation ownership, payment request construction, and create/reuse command metadata stay here.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See the platform documentation map in [`../../../docs/index.md`](../../../../docs/index.md).

`PaymentCheckoutReceiptStatus` shows the captured, authorized, pending, or
cancelled state returned by Payment at checkout. An unrecognized state stays
unconfirmed; an authorization is not payment capture.
