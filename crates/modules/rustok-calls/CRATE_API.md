# rustok-calls / CRATE_API

## Role

`rustok-calls` owns the sovereign domain capability for WebRTC Calls & Conferencing in RusToK.

Persistence entities are **crate-private**. Consumers interact exclusively through owner DTOs,
services, or explicit ports. Direct cross-crate SeaORM table access is forbidden.

## Public surface

Deliberate public modules and exports:

- `domain` — `CallsStatus` lifecycle state;
- `dto` — owner command, input, and response data contracts;
- `error` — `CallsError`, `CallsResult`;
- `events` — domain event descriptors;
- `integrations` — capability bridges for search, cache, media, translation;
- `module` — `CallsModule` lifecycle and migration provider;
- `services` — `CallsService` and transaction orchestration.

`entities` and `migrations` are crate-private.

## Primary entry points

- [`CallsModule`](src/module.rs): Platform module registration and migration descriptor.
- [`CallsService`](src/services/mod.rs): Domain application service.

## Invariants

- Tenant isolation: All queries and commands strictly enforce `tenant_id` scoping.
- Concurrency: Write operations execute within explicit transaction boundaries.

## Platform Capability Bindings

- **Events**: The crate declares event descriptors. Publication through the transactional Events writer is pending.
- **rustok-tenant**: Multi-tenant data isolation (`TenantId`)

## Domain Collaborations

- None (isolated domain service)

## Minimum Contract Set

### Input DTOs/Commands
- `CallsSummary` data transfer object.

### Domain Invariants
- Tenant isolation: All queries and commands strictly enforce `tenant_id` scoping.
- Concurrency: Write operations execute within explicit transaction boundaries.

### Events / Outbox Side Effects
- The local event DTOs describe the planned facts. They are not wired to the shared transactional publisher.

### Errors / Failure Codes
- Strongly-typed `CallsError` with structured failure categories.
