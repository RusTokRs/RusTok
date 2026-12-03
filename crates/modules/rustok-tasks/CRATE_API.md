# rustok-tasks / CRATE_API

## Role

`rustok-tasks` owns the sovereign domain capability for Team Issues & Tasks in RusToK.

Persistence entities are **crate-private**. Consumers interact exclusively through owner DTOs,
services, or explicit ports. Direct cross-crate SeaORM table access is forbidden.

## Public surface

Deliberate public modules and exports:

- `domain` — `TasksStatus` lifecycle state;
- `dto` — owner command, input, and response data contracts;
- `error` — `TasksError`, `TasksResult`;
- `events` — domain event descriptors;
- `integrations` — capability bridges for search, cache, media, translation;
- `module` — `TasksModule` lifecycle and migration provider;
- `services` — `TasksService` and transaction orchestration.

`entities` and `migrations` are crate-private.

## Primary entry points

- [`TasksModule`](src/module.rs): Platform module registration and migration descriptor.
- [`TasksService`](src/services/mod.rs): Domain application service.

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
- `TasksSummary` data transfer object.

### Domain Invariants
- Tenant isolation: All queries and commands strictly enforce `tenant_id` scoping.
- Concurrency: Write operations execute within explicit transaction boundaries.

### Events / Outbox Side Effects
- The local event DTOs describe the planned facts. They are not wired to the shared transactional publisher.

### Errors / Failure Codes
- Strongly-typed `TasksError` with structured failure categories.
