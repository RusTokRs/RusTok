# rustok-order-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Module-owned storefront UI package for `rustok-order`.

## Purpose

- Own storefront checkout result/order handoff presentation.
- Own complete-checkout request DTO construction for the storefront action handoff.
- Keep order status display policy outside umbrella `rustok-commerce`.
- Ship package-owned `storefront/locales/en.ftl` and `storefront/locales/ru.ftl` bundles declared through `[provides.storefront_ui.i18n]`.
- Resolve manifest-entry copy from the host-provided `UiRouteContext.locale`; do not negotiate locale inside the package.

## Entry points

- `src/core.rs` — Leptos-free checkout result handoff view-model and action-label policy.
- `src/transport.rs` — framework-free complete-checkout request DTO, command metadata, create-fulfillment policy, and normalization facade used by host orchestration during the compatibility window.
- `src/ui/leptos.rs` — Leptos render adapter for the order checkout result handoff; action components emit order-owned request DTOs instead of raw cart ids.

## Interactions

`rustok-commerce-storefront` may pass aggregate checkout completion snapshots into this package and execute the async native/GraphQL orchestration callback, but checkout result presentation, complete-checkout request construction, and completion command metadata stay here.

The native callback uses Commerce staged checkout orchestration and receives host state through `HostRuntimeContext` DB/event-bus handles rather than a host-wide `AppContext`. Commerce selects the public Product catalog read port once from the host; this package no longer imports Product runtime directly. A missing Product capability blocks fresh planning while an admitted, exact completed receipt can still replay.

## Private order reads

Order detail and history mount under a verified authenticated Auth UI scope.
Scope changes retire the previous search selection, filters, clipboard feedback
and resource projections. The resource also matches the selected order ID or
status filter before presenting a response. CSR reads use captured Auth UI
bearer and tenant credentials; native reads use the Auth-owned
`AuthorizedBrowserClient` and the host-selected `CommerceOrderReadRuntime`.
Native admission checks the human actor, tenant and storefront module/channel,
resolves the buyer through the host-selected Customer read port used by Cart,
and verifies the returned order's
tenant and customer before exposing it. No guest or alternate transport fallback
is used for these private reads. The guest-capable checkout command is unchanged.
These source changes require locked CSR/SSR/hydrate builds and mounted account
switch/browser verification.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See the platform documentation map in [`../../../docs/index.md`](../../../../docs/index.md).

`OrderCheckoutReceipt` presents the Order owner's confirmed ID, status and
total. The order lookup link needs an enabled Order module and an authenticated
session. Delivery estimates are not displayed without owner data.

Order tracking presents milestones only when Order supplies their timestamps.
Tracking numbers and carriers come from the owner; unrecorded delivery
information is not estimated or synthesized. Displayed amounts remain the
owner's exact decimal strings.

Order detail separates the buyer contact, destination and order note. Only
recorded fields are shown: a contact or note alone does not imply shipping.
Checkout metadata is preferred per field; older flat fields are still read.

Customer history requests 30 orders per page from the owner. Previous/Next use
the current page and the owner's `has_next`; selecting a different status
starts at page one. Only the current Auth scope and matching page/filter
response may populate the list.


### Checkout details

The Order storefront owns the buyer contact and delivery-address fields embedded
in Commerce checkout. It validates and forwards the customer, optional destination,
and notes as order command metadata on both supported transports. Address fields
are required only when the Cart has delivery groups. The host does not store the
draft; the mounted checkout keeps it in memory and freezes the first submitted
request for an explicit retry.
