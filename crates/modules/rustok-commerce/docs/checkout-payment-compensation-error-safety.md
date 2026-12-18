# Checkout payment compensation error safety

Status: **source-reviewed / unvalidated**

## Host selection

The server publishes one selected `CheckoutPaymentCompensationPort` for REST,
GraphQL, native checkout recovery, admin compensation and its sweep. It preserves
an injected provider. The standard embedded implementation receives the selected
Payment provider registry at server composition, not inside compensation.

Missing Payment or Order prevents a new lease and any owner side effects. Completed
compensation still replays read-only. A Payment refusal does not fall back to the
local provider or allow Order, Inventory or Cart compensation to proceed.
An invalid collection identity is refused, and a response reporting captured funds
requires reconciliation even if it also reports a cancelled status.

## Scope

The mounted Commerce checkout compensation facade is now
`checkout_compensation_error_safe.rs`. It retains
`checkout_compensation_owner_ports.rs` privately and adapts payment, order,
inventory, and cart owner errors before the retained Commerce mapper.

This document records the payment side of the combined four-owner facade.

## Payment boundary policy

The selected Payment compensation port is wrapped. The wrapper preserves the canonical request and
response, delegated `PortContext`, `PortError.kind`, exact owner `code`,
`retryable`, successful snapshot, and compensation ordering.

Owner message text is replaced by a static Commerce-owned message before public
error construction or retryable journal persistence. The manual-reconciliation
code receives `Checkout payment compensation requires manual reconciliation`.

Diagnostics contain only bounded context/request shapes, owner classification,
message presence/length, and a redacted token. Retained compatibility diagnostics
are suppressed for payment, order, inventory, and cart; unrelated labels still
forward.

## Preserved behavior

The compensation sequence remains Payment, Order, Inventory, then Cart. Payment
verifies tenant, cart and checkout ownership on the persisted collection before
accessing the provider journal, even with an explicit collection ID. An explicit
mismatch stops for reconciliation; it does not trigger collection discovery. Owner
writes retain the checkout binding when applying collection metadata updates.
An external cancellation uses the provider identity from the collection's committed
authorization; request metadata cannot override that identity.

Commerce checks the returned identity against any recorded ID, the cancelled state,
and that no funds were captured before continuing to Order.

## Remaining work

The checkout compensation owner-port consumer mapper is source-closed for all four
owners. Broader ecommerce adapters, non-`PortError` envelopes, and compile/runtime
evidence remain open.

## Validation disclosure

No tests, Node verifiers, Cargo commands, formatting, payment-provider calls,
database scenarios, restart scenarios, remote-port scenarios, workflows, or CI
were run.
