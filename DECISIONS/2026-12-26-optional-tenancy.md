# Optional tenancy and transparent application isolation

- Date: 2026-12-26
- Decision status: Superseded
- Implementation status: Not applicable
- Owners: Platform, Tenant, Distribution, Installer and Modules
- Extends: [Typed tenant resolution](./2026-07-17-typed-tenant-resolution.md) and [Root Tenant and native module grants](./2026-12-25-root-tenant-module-grants.md) when Tenant is installed
- Supersedes: The assumption that installing Tenant is a prerequisite for ordinary applications
- Superseded by: [Core Tenant and transparent application isolation](./2026-12-26-core-tenant-isolation.md)

## Context

An extension written for one installation must work unchanged when a host
serves several isolated installations. Passing a tenant UUID or a renamed
workspace object to every extension makes isolation depend on every author.
This also couples a single installation to the Tenant schema and lifecycle.

## Decision

An installation runs without the Tenant package. Installing Tenant adds
selection, administration, lifecycle and isolation between installations.
The host selects the execution environment before dispatch. The same domain
code and extension contract serve both cases. A module can open a repository,
read its own settings, send an event or enqueue work without knowing how many
installations the host serves. Third-party and built-in modules follow the
same rule.

The existing routing and Root decisions govern deployments **with** Tenant.
No Root record, synthetic default tenant, tenant API, header, grant row or
Tenant administration screen is required in a deployment **without** it.

## Sources of truth and ownership

- Deployment and Distribution select the installed capabilities. Installer
  establishes the ordinary installation and its settings independently.
- Tenant owns selection and lifecycle when installed. The host binds storage,
  identity, locale, settings and infrastructure to the admitted execution.
- Modules owns composition and effective module availability. The host
  enforces admission before dispatch. Domain owners define ordinary feature
  settings and business rules.

## Invariants

Adding or removing Tenant changes no unrelated module's source, manifest,
schema declaration, UI, command signature or business logic. A new module
must not need a Tenant import, selector, column, filter, factory, header,
deployment switch or special execution callback. A generic name for the same
required identifier would still violate this rule.

## Non-goals

The decision does not allow removing existing isolation predicates before
their replacement is proven. It does not require rewriting business tables
for every deployment or introducing a second module registry.

## Data, transaction, and concurrency boundary

The host binds the data store and transaction before any domain operation.
Isolation must cover raw queries, uniqueness, references and concurrent
writes. Connections and pooled resources cannot retain previous selections.
Shared tables with handwritten filters remain migration work. Never expose
an unrestricted shared connection to a module relying on host isolation.
A module's writes and outbox records commit in the same bound transaction.

## Context dimensions

Authentication, permissions, language, channel and business settings remain
available independently. HTTP, GraphQL, CLI, scheduled jobs and independent
services use the same isolation guarantee. Module code receives only facts
its operation actually uses, such as a default language.

## Events and projections

Infrastructure carries the binding through queue delivery, retries, receipts,
cache keys, files, search and projections. Workers restore it before dispatch.
No domain payload field or extension-managed prefix is needed for isolation.

## Failure semantics

Absence is a deliberate deployment choice. Failure of an installed provider,
an ambiguous identity or an invalid selection denies access. Never retry on
another installation or fall back to an unisolated store.

## Migration and cutover

First establish a tenant-free installation, migration chain and execution
path, including an unchanged extension. Verify the same extension with
Tenant enabled. Move existing adapters behind that boundary before retiring
legacy keys or dependencies. Preserve existing installation identity, data,
receipts, revisions and access decisions. Removing Tenant from a deployment
with several data sets requires explicit selection and isolation of the
retained installation. Never merge data or pick the first row automatically.

## Alternatives considered

Mandatory Root rows keep the extension installed in every deployment.
Per-module checks make omissions a cross-installation data leak. Renaming
the identifier leaves the same authoring burden.

## Verification

Build and initialize a distribution excluding the Tenant implementation,
ports, migrations and admin clients. Run an unchanged extension through its
normal entry points. Bind the same extension to two isolated installations
with identical local keys. Verify reads, writes, jobs, cache, files, settings,
replay, concurrent requests and withdrawal for one installation. Confirm that
a missing provider in a configured multi-installation deployment fails closed.

## Consequences

The current required Tenant entry and fixed routing profile do not satisfy
this decision. Removing a dependency alone cannot establish isolation. The
platform must provide the execution boundary before domain migrations begin.
