# Core Tenant and transparent application isolation

- Date: 2026-12-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: Platform, Tenant, Distribution, Installer and Modules
- Extends: [Typed tenant resolution](./2026-07-17-typed-tenant-resolution.md) and [Root Tenant and native module grants](./2026-12-25-root-tenant-module-grants.md)
- Supersedes: [Optional tenancy and transparent application isolation](./2026-12-26-optional-tenancy.md)
- Superseded by: None

## Context

A project can start as a single installation and grow into a SaaS deployment.
Keeping one core implementation lets both modes benefit from improvements
to provisioning, routing and isolation. Application authors should be able
to ship the same module to either deployment.

## Decision

Tenant remains a required core module in every RusToK distribution.
The deployment chooses how the platform selects a project. Single-tenant
mode pins one project. Multi-tenant mode resolves the project before
admission. Switching modes preserves Root and the application contract.

## Sources of truth and ownership

Distribution registers Tenant. Installer binds Root. Tenant owns project
identity and lifecycle. Modules owns grants and effective module availability.
The host enforces admission and binds infrastructure before dispatch.
Domain owners define business operations and settings.
Tenant has no Channel dependency and no language-policy authority; see
[Channel-owned language policy](./2027-01-01-channel-owned-language-policy.md).
The Core packaging decision does not establish an application-level dependency.

## Invariants

Built-in and marketplace modules use the same business inputs in both modes.
Authors need no Tenant dependency, identifier, selector, schema column,
filter, grant check or special callback. Passing the same identifier under
a workspace name would still expose tenancy to application code.

## Non-goals

A distribution without Tenant is outside the target architecture.
Core registration alone does not guarantee data isolation.

## Data, transaction, and concurrency boundary

The platform must isolate queries, uniqueness constraints, references and
writes, including concurrent work and reused connections. Business changes
and outbox records share the bound transaction. Never give an extension
relying on that isolation an unrestricted connection to shared data.

## Context dimensions

The host binds the project consistently across requests, jobs, CLI and
remote calls. Authentication, permissions, channel and language retain
their own semantics. Modules receive only the facts their operations use.

## Events and projections

Infrastructure preserves the binding across event delivery, retries, cache,
files, search and projections. Workers restore it before dispatch.

## Failure semantics

Failed resolution or unavailable authority denies access. Never fall back
to Root on failure. Withdrawing a grant blocks the affected operation for
that project and preserves settings, revisions and command receipts.

## Migration and cutover

Keep core registration and the existing migration chain. Move scope handling
behind platform adapters incrementally. Retain existing keys, predicates
and constraints until the replacement provides equivalent isolation for all
readers and writers, including background work.

## Alternatives considered

Optional packaging adds a second bootstrap and upgrade path. Delegating
isolation to each extension makes a single missed filter a data leak.

## Verification

Exercise an unchanged module in single-tenant mode and after enabling
multi-tenant routing. Confirm Root identity, settings and command replay.
Use identical local keys in two projects and check concurrent reads, writes,
jobs and derived data. Withdraw one grant and confirm the other project
continues to work. Verify denial on resolution failure.

## Consequences

Every installation maintains Tenant and its schema. SaaS support can evolve
inside the platform while application authors keep one implementation.
