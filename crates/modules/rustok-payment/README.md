# rustok-payment

## Purpose

`rustok-payment` is the default payment submodule of the `Ecommerce` family.

## Responsibilities

- Own payment collection and payment-attempt storage.
- Provide cart collection read and create-or-reuse ports selected by the host for REST,
  GraphQL and the native storefront. Commerce admits the Cart first, and native collection
  operations do not fall back to local Payment storage when a provider is absent.
  Native refund summaries use the host-selected Order read for customer ownership and
  the selected Payment order-read port for the bounded refund list.
- Own refund record storage and basic refund lifecycle for the default manual flow.
  The admin refund command resumes a journaled provider refund using the stored request and
  provider key. It claims the journal before sending, reuses recorded success without
  contacting the provider, and does not retry an unknown outcome.
- Own tenant-scoped provider-operation journals; operation reads and lifecycle mutations require the canonical tenant identity, and collection/refund ownership is enforced before journaling.
- Prepare a stable payment boundary for checkout orchestration.
- Keep payment state transitions isolated from the ecommerce umbrella.
- Provide a built-in manual/default payment flow for the current stage.
- Expose a payment-owned provider SPI registry with external registration validation and side-effect-free runtime-mode guardrails before adapter invocation.
- Bound provider operation request/result payloads, provider references, and idempotency keys at the SPI boundary before external execution or durable journal persistence.
- Keep public webhook delivery-id and replay/idempotency hints independent; verified provider output remains authoritative for both identities. Provider-event admin authentication failures are 401, while authenticated permission denials are 403.

## Interactions

- Depends on `rustok-core` for module contracts and payment permission vocabulary.
- The serving host selects the defining `rustok-payment-ports` capabilities for Commerce, including the independently selected live observer and processed reversal recovery read; native Payment is not a Commerce production dependency.
- Links to carts, orders, and customers by identifier without taking ownership of those domains.

## Entry points

- `PaymentModule`
- `PaymentService`
- `providers::*`
- `dto::*`
- `entities::*`

See also `docs/README.md` and [CRATE_API.md](CRATE_API.md).
