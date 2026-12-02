# Documentation `rustok-core`

`rustok-core` is the base foundation crate (shared library) of the platform, not
a platform module (`RusToKModule`). It defines shared typed contracts, errors, security primitives
and other invariants that the remaining RusToK modules rely on.

## Purpose

- publish the canonical shared foundation contract for platform and domain modules;
- keep typed primitives and basic invariants outside host- and domain-specific code;
- reduce duplication of cross-module contracts without turning `rustok-core` into a runtime bucket for any logic.

## Responsibilities

- typed primitives and shared value objects (e.g., `UserRole`, `UserStatus` for RBAC);
- basic error/validation helpers and security contracts;
- foundation event contracts: canonical event re-exports, in-memory transport, bus stats, observability for backpressure, dispatcher retry semantics, dispatch delay hooks, and cooperative dispatcher stop/drain (`request_stop` + `join`, with abort as the emergency fallback);
- reject invalid root envelopes at the in-memory event-bus ingress through the canonical `rustok-events` validation contract;
- flex/custom-fields schema contracts (`field_schema`);
- live owner-table text predicates (`table_search`). The caller supplies the
  schema column and applies authorization, filters, count and pagination.
- shared API surface for the foundation layer;
- migration assessment facts shared by schema tooling and module preflight,
  with explicit unknown evidence and conservative diagnostic projection;
- absence of domain-owned runtime orchestration and transport-specific logic.
- absence of neutral module-port DTO/error contracts: `Port*` belong to `rustok-api` and are not re-exported from core/prelude.

## Integration

- used by virtually all `rustok-*` crates as a foundation dependency;
- `apps/server` and runtime modules depend on typed contracts, but should not pull shared logic back into the host layer;
- `rustok-events`, `rustok-rbac`, `rustok-content` and other foundation/domain crates must remain on top of `rustok-core`, not the other way around;
- `rustok-auth` owns the canonical auth lifecycle; `rustok-core` does not duplicate auth-specific services, repositories or migrations;
- any new cross-module primitives should go here only if they are truly shared and do not belong to a single bounded context.

## Basic email syntax

`utils::is_valid_email` validates the supported unquoted mailbox syntax,
including nonempty dot-separated local atoms and domain labels, domain label
hyphen placement, 63-byte ASCII label bounds, and the existing address and
local-part byte limits. This is not a DNS lookup, mailbox verification or
complete internationalized-domain validation. Auth owns identity normalization
and delegates basic syntax to this shared helper.

## Verification

- `cargo test -p rustok-core`
- `cargo check -p rustok-core`
- targeted tests for typed primitives, validation helpers, security contracts, event observability contracts and dispatcher retry/latency contracts

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)

## SQL transaction retry admission

`resilience::retry::rollback_for_transaction_retry` consumes a transaction,
classifies only PostgreSQL driver 55P03/40P01/40001, requires successful
explicit rollback and permits at most two retries (25–37/50–75 ms jittered backoff).
A caller must recreate admission and authorization from scratch and limit
use to SQL-only pre-commit failures. No commit error is eligible through
this API; generic RetryPolicy does not establish rollback or authority.
Host OAuth consent revoke and standalone RBAC committed role replacement
consume this contract. Auth admin and GraphQL retries are not generally wired;
regressions unrun.
