# Cart checkout owner admission context

## Current owner contract

The mutable four-operation snapshot adapter was removed during Cart public
contract migration on 2026-12-29. The executable checkout preparation path
is the admitted atomic handle under Commerce's durable checkout lease.
The existing portable Cart lifecycle port is host-composed through the
guarded owner and the bound atomic adapter; the latter only adopts a prepared
snapshot, refuses context mutation and cannot independently prepare a cart.
The internal snapshot reader in `src/checkout_snapshot.rs` is read-only and
retains the same canonical hash and projection.

## Admission and diagnostics

The read snapshot helper requires read policy before tenant parsing and
native lookup. The canonical bound lifecycle commands retain write
semantics before scope validation and any Cart mutation. The prepared
state cache validates exact tenant and Cart identity before returning the
frozen snapshot, and a missing scope proof is a typed not-found result.
The native Cart owner remains the only storage/transaction authority.

Snapshot read diagnostics retain operation, phase, typed error classification,
context shape (lengths, presence flags and counts) and retryability,
not raw tenant/actor/credential/error text. The atomic guarded public
boundary classifies technical failure at error severity and ordinary
validation/conflict at warning severity. Its public envelope retains typed
code, kind and retryability, using bounded messages without interpolating
owner text. Completion and release use the existing lifecycle owner
transitions, never the removed snapshot abandonment path.

## Verification

The four scoped checkout source guards now assert the real read-only and
atomic lifecycle paths rather than maintaining dead mutable adapter
markers:

- `verify-cart-checkout-admission-context.mjs`
- `verify-cart-checkout-local-error-context.mjs`
- `verify-cart-checkout-service-error-context.mjs`
- `verify-cart-checkout-tenant-context.mjs`

The [Cart implementation plan](implementation-plan.md) records the actual
Rust, source and host verification for each cut. No remote, deployed, or
PostgreSQL restart acceptance is inferred from these source guards.
