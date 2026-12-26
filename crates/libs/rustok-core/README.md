# rustok-core

## Purpose

`rustok-core` is a Platform Foundation Crate (shared library), not a platform module (`RusToKModule`).
It owns the minimal platform-wide runtime contracts used across RusToK.
Shared transport-neutral primitives are owned by `rustok-api`; domain contracts live in the owning ports packages.
Core consumes `rustok-cache-ports` without re-exporting its backend contract.

## Responsibilities

- Define the base module traits and registry-facing contracts.
- Own the common physical restore identity, migration fence and exact journal observation used by independent recovery diagnostics.
- Own `MigrationSafetyAssessment`, the shared additive/maintenance/unknown
  migration fact vocabulary. Diagnostics never determine safety or grant
  deployment authority.
- Define runtime identity, RBAC, security-context, ID, and error primitives; permission DTOs are consumed from `rustok-api`.
- Define the shared retention-policy vocabulary and deadline validation used by evidence-owning domains.
- Provide custom-fields schema decoding, validation, and attached-value locale
  resolution using field definitions and values supplied by the caller.
- Provide `table_search::TableSearch` for a bounded text predicate over a
  caller-selected column and share the PostgreSQL query syntax with ranked Search.
- Re-export canonical foundational runtime contracts from dedicated modules.
- Expose event foundation contracts, including EventBus stats, in-memory transport reliability, and backpressure observability controls, dispatcher retry semantics, and dispatch latency hooks.
- Keep host transports, owner persistence and UI out of shared helpers.
- Remain free from domain-specific orchestration logic (auth lifecycle, user CRUD, commerce flows).

## Entry points

- `RusToKModule`
- `ModuleRegistry`
- `Rbac` / `SecurityContext`
- `generate_id`
- `EventBus` / `MemoryTransport`
- `AcknowledgedModuleDelivery` for broker and relay adapters that wait for local module effects
- `BackpressureController`
- `CustomFieldsSchema`
- foundational runtime types re-exported from `src/lib.rs`

## Interactions

- Used by all `rustok-*` domain and support crates as the common contract layer.
- Used by `apps/server` as the composition root for module registration and shared primitives.
- Works alongside `rustok-events`, which now owns canonical event schemas and validation rules.
- Works alongside `rustok-auth`, which owns canonical auth primitives, credential hashing, and JWT lifecycle.
- Used by `rustok-mcp`, `rustok-ai`, and other capability crates without pulling host-specific dependencies into the core layer.

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Crate docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

## Known Limitations / Pending Implementation

The existing bus/dispatcher/Memory path now acknowledges matching root and sealed module
handlers on the Outbox relay path without changing event wire formats. The generic root broadcast
API remains best-effort. Lifecycle/capacity/no-handler/failure refusals are source-wired;
no second queue or domain publisher is introduced. The new regression definitions remain
uncompiled/unrun; source format/parser/guards do not prove runtime behavior, shutdown races,
real Iggy or Outbox recovery. See the [public contract](CRATE_API.md#acknowledged-sealed-module-delivery-2026-11-01-source-only),
[live plan](docs/implementation-plan.md#acknowledged-sealed-module-delivery-2026-11-01-source-only),
and [root-delivery decision](../../../DECISIONS/2026-11-18-acknowledged-root-event-delivery.md).

SQL-only transaction retry admission is owned by `resilience::retry`:
classify driver PostgreSQL SQLSTATE, explicitly roll back, and bound retries.
Do not use generic RetryPolicy for authorization transactions or unknown commits.

## Transactional Events publisher for owners

The composed host and Events database publisher explicitly select
`events::TransactionalEventBus::new_strict`, including in mixed test graphs.
Historical direct test consumers of `new` still need to select the explicit
non-durable constructor before Core can remove its feature-dependent behavior. Use
`append_contract_in_tx` for a fresh sealed event that must commit with an
owner mutation, and `TransactionalEventWriter::write_event` for a validated
root envelope. Neither operation publishes outside the supplied transaction,
including with the test transport fallback enabled. Missing or unsupported
writers are errors; the owner decides whether to roll back. Durable replay
with a known envelope identity uses `publish_contract_once_in_tx` instead.

## Event dispatch admission boundary

`events::EventDispatchFence`, `with_event_dispatch_fence` and
`check_event_dispatch` carry a caller-owned admission check through an awaited
transport future without a dependency on Outbox. An active fence can refuse
a mismatched event or exhausted authority. It must release database locks
before returning; the check is not a remote broker token. Direct callers
without a fence retain the existing behavior. Do not spawn/detach an effect
from a scoped transport; task-local authority does not follow spawned work.
