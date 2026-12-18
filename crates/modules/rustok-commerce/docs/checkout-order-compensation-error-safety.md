# Checkout order compensation error safety

Status: **source-reviewed / unvalidated**

## Host selection

The server composes one `Arc<dyn CheckoutOrderCompensationPort>` and preserves any
host-selected implementation. REST and GraphQL checkout recovery, the native
Order storefront, and the admin compensation command and sweep take that same
selection. The default embedded implementation is installed in server composition,
not created as a fallback by compensation.

If either Order or Payment compensation is unavailable, a new attempt does not take a
compensation lease or call any owner. A completed compensation can still replay from its journal without Order.
A selected rejection keeps its owner outcome and does not trigger a local retry;
the pre-existing Payment-before-Order sequence for admitted compensation is unchanged.

## Scope

The mounted `checkout_compensation_error_safe.rs` facade adapts payment, order,
inventory, and cart owner ports while retaining
`checkout_compensation_owner_ports.rs` as private business logic.

This document records the order side of the combined four-owner facade.

## Order boundary policy

The facade wraps the injected `CheckoutOrderCompensationPort`. It delegates
the original context and request and preserves the successful snapshot,
`PortError.kind`, exact owner `code`, and `retryable`.

Owner message text is replaced before the retained mapper sees it. The
manual-reconciliation code receives
`Checkout order compensation requires manual reconciliation`; other messages are
selected statically from `PortErrorKind`.

Diagnostics contain bounded context/request shapes, owner classification,
message presence/length, and a redacted token only. Retained compatibility events
are suppressed for payment, order, inventory, and cart.

## Preserved behavior

The Order provider still validates its checkout identity and lifecycle. Commerce checks
the returned Order ID and cancelled status. The existing compensation steps and journal
transitions are unchanged once the selected Order capability is admitted.

## Remaining work

The checkout compensation owner-port consumer mapper is source-closed for all four
owners. Broader ecommerce adapters, non-`PortError` envelopes, and compile/runtime
evidence remain open.

## Validation disclosure

No tests, Node verifiers, Cargo commands, formatting, order scenarios, database
scenarios, restart scenarios, remote-port scenarios, workflows, or CI were run.
