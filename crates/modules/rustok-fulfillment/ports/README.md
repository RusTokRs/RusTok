# rustok-fulfillment-ports

Fulfillment's shipping option read contracts. `ShippingOptionReadPort` serves
storefront lists and individual projections; `ShippingOptionAdminReadPort`
serves administrative lists. Responses retain the existing wire shape.

Add one binding in the module's runtime registration hook:

```rust,ignore
extensions.insert(rustok_fulfillment_ports::ShippingOptionReadBinding {
    storefront: storefront_reader,
    admin: admin_reader,
});
```

The fields take `Arc<dyn ShippingOptionReadPort>` and
`Arc<dyn ShippingOptionAdminReadPort>`. One provider can implement both.
The host selects them as a pair through
`Option<ShippingOptionReadBinding>`; an explicit `None` or disabled owner
cannot revive a stale binding or local default. It does not fill in one
reader from a different provider. Commerce and Cart consume the selected
pair without constructing an owner; detached schemas explicitly bind it. No Commerce or Fulfillment engine dependency is
needed in the provider for this registration. The server applies its
normal projection checks. See [administrative commands](#shipping-option-administrative-commands) for writes.

A separate Cargo workspace using these workspace crates by path must mirror
the root `fluent-bundle` and `fluent-syntax` patches while `rustok-api` uses the
vendored localization runtime. Cargo does not inherit patches from a path
dependency's workspace.

## Shipment lifecycle reads

A trusted native module can supply shipment detail, filtered pages and
latest-by-order through `FulfillmentReadPort`, independently of the shipping
option catalog. Register one reader from the module registration hook:

```rust,ignore
extensions
    .get_or_insert_with(rustok_fulfillment_ports::FulfillmentLifecycleReadBinding::default)
    .register(shipment_reader)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

A second registration returns a conflict; propagate it from the registration
hook instead of choosing a reader by load order. The server prefers this binding over cached or built-in readers and shares the
selection across Commerce. It must represent the same Fulfillment authority as
the corresponding writers, not a second catalog of shipments. The adapter must honor the caller's tenant,
authority and deadline; failures are returned as typed errors, never retried
against embedded storage. A page includes the complete items for its
shipments and its total, but subsequent calls do not share a snapshot.
Administrative reconciliation requires `fulfillments:manage`; if unsupported,
the default method returns typed unavailability, not an empty queue.
The native reader remains the default at host composition when the owner
is enabled and no binding is configured. The selected public
`Option<Arc<dyn FulfillmentReadPort>>` is authoritative in Commerce
(including explicitly withheld `None`); a disabled owner or missing
selection is a typed refusal. Detached schemas explicitly bind a reader,
not a local fallback. This does not introduce a remote transport or change
shipment or shipping-option writes.

## Shipping option administrative commands

A trusted native module can implement all four operations of
`ShippingOptionAdminCommandPort` without linking Commerce or the Fulfillment
engine. Register one writer for create, update, deactivate and reactivate:

```rust,ignore
extensions
    .get_or_insert_with(rustok_fulfillment_ports::ShippingOptionAdminCommandBinding::default)
    .register(shipping_option_writer)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

The host rejects duplicate registration through this hook and uses the
registered writer for both admin REST and GraphQL. The host publishes
`Option<Arc<dyn ShippingOptionAdminCommandPort>>` separately from the
read pair. The embedded owner is a host-composed default only when enabled
and no explicit selection exists; explicit withdrawal is typed unavailable.
The portable `ShippingOptionAdminCommandRuntime` retains the same
registered-writer validation and type identity (root re-export).
Once selected, an error is returned to the caller; it does not redirect
a write to another owner or derive write authority from a read binding.

Admin entry points derive a tenant-bound principal, attach the checked
`fulfillments:create` or `fulfillments:update` grant and pass the existing
deadline and idempotency key. REST still requires the caller's
`Idempotency-Key`; GraphQL retains its per-invocation key and does not promise
deduplication across client retries. Recognition of a key does not bypass
authorization. The result must belong to the tenant and the requested option,
and reflect the requested activation state when applicable.

A writer is an adapter to the same Fulfillment authority, not a second catalog
or receipt ledger. It must preserve input validation and translation revision
compare-and-set, atomic mutation/receipt/translation journal settlement,
payload and operation conflicts, and exact replay. Keep in-flight and replay
identities valid across deployment changes. Errors and unknown commit outcomes
must not be disguised as success or retried using another adapter. No remote
protocol, new ledger, or live provider switch is introduced here.

## Lifecycle, manual creation and recovery commands

`FulfillmentAdminCommandPort` and `FulfillmentAdminCreateCommandPort`
publish the existing lifecycle, manual-create, label-retry, provider
resolution, local-persistence recovery and quarantine contracts. Register
one writer through `FulfillmentAdminCommandBinding` or
`FulfillmentAdminCreateCommandBinding`; duplicate slot registration
is a typed conflict. Host selection publishes independent optional
public Arcs, with explicit withdrawal and disabled Fulfillment failing
closed. The native owner is assembled only by the host over its
selected carrier registry, Order reader and native shipment stock
participant. Native root reexports retain the same DTO/runtime type
identity; the defining package owns input validation, request and
provider result shapes but opens no transaction and executes no carrier.
The selected adapter must preserve caller context, exact idempotency
identity, original owner journal, unknown outcomes and owner-local stock
transaction; recovery must not recreate an operation or switch owners.

## Checkout execution (ensure/adopt and exact recovery)

`CheckoutFulfillmentExecutionPort` is the defining neutral contract for
both operations. Register one authority, not a write/read pair from different
providers:

```rust,ignore
extensions
    .get_or_insert_with(rustok_fulfillment_ports::CheckoutFulfillmentExecutionBinding::default)
    .register(checkout_execution)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

The host publishes `Option<Arc<dyn CheckoutFulfillmentExecutionPort>>`;
explicit withdrawal or excluded Fulfillment fails closed. Built-in native
composition belongs to the host alone. Ensure returns the dense index-ordered
set under one tenant, checkout operation, order, customer and plan hash;
read returns the complete set in request order, including an exact empty set
for no-fulfillment checkout. The owner retains persisted operation identity,
atomic adoption, lifecycle and receipt rules. The portable response validator
checks selected projections against the expected scoped identities, item
provenance and quantities and active/completed lifecycle; mismatched replies
require reconciliation, not automatic replay or compensation against another
provider. Native factories re-export the same Rust contract types.

## Trusted paid-order label recovery

`PaidOrderLabelRecoveryPort` binds the projected pending create-label queue,
keyset sweep and retained-operation retry to one owner authority. Register
one native host-worker capability through `PaidOrderLabelRecoveryBinding`;
a second registration conflicts. Cross-tenant page scans are available only
to this trusted worker capability (not a tenant request, remote API or broker
endpoint). Tenant/order discovery and retry require the paid-label service
actor and deadline. The queue exposes no raw provider payload, result or
saved key. The consumer validates scope, unique ordered identities and cursor
progress before dispatch; the owner rechecks immutable operation and parent
identity and forwards the remaining budget to the existing durable command.
The owner retains the paid-order claim fence, journal transition, idempotency
key, provider result and receipt. Explicit withdrawal prevents both event and
sweep selection at host activation; no local fallback. An alternate explicit
admin-create selection alone cannot synthesize a matching native queue.
