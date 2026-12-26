# Root Tenant and native module grants

- Date: 2026-12-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Tenant, Installer, Modules, Auth, RBAC and Server
- Extends: [Tenant selection](./2026-07-17-typed-tenant-resolution.md), [Module policy](./2026-07-22-effective-module-policy-decision.md), [Lifecycle revision](./2026-08-20-static-module-lifecycle-revision.md)
- Supersedes: None
- Superseded by: None

## Context

Fixed and request-derived routing select ordinary tenants. The installation
needs a permanent tenant identity whose current SuperAdmin can manage other
tenants and their optional native modules. Existing enablement is a tenant
preference and also carries retained settings.

## Decision

Installer establishes the installation's single Root Tenant binding in Tenant
on verified completion. A current direct Root Tenant SuperAdmin session can
administer tenants and assign optional native modules. Switching the runtime
profile preserves the binding and requires redeployment.

Modules stores an independent allowed flag on the existing tenant/module
association. Default allowance preserves existing availability. Removing
allowance withdraws the module before dependency evaluation. Reinstating
allowance makes the retained intent eligible for policy evaluation again.

## Sources of truth and ownership

| Fact | Owner |
| --- | --- |
| Permanent Root UUID and tenant lifecycle | Tenant, established by Installer evidence |
| Direct session and current built-in SuperAdmin membership | Auth and RBAC |
| Registered and composed native module, grant, intent and effective decision | Modules and the serving composition |
| Active runtime routing profile | Deployment configuration |

## Invariants

The binding is unique, immutable and references an active tenant. Only
multi-tenant runtime admits Root-managed customer creation. Host operator
authority has its existing separate admission. Core modules are immutable.
Grant denial preserves the tenant's enablement intent and stored settings.

## Non-goals

Artifact installation and capability grants retain their own authority.
This decision leaves native settings ownership with the existing lifecycle
aggregate defined by the [settings ADR](./2026-09-22-platform-module-settings-architecture.md).
The Modules service enforces grants through the existing effective policy contract.
Declaring modules retain their settings semantics and existing scoped readers.

## Data, transaction, and concurrency boundary

Grant commands use the tenant/module lifecycle CAS and owner operation
receipts. Grant writes serialize with active lifecycle claims. The update,
policy transition and exact success receipt commit together. Authoritative
reads evaluate the grant, while commit-time readers use the existing policy
cursor. A grant command never runs a lifecycle hook.

## Context dimensions

Bind the direct actor and acting Root tenant independently of the explicitly
selected target tenant. Receipts bind both to the desired allowance and
expected revision. Tracing uses the current trace or the command identity.
Grant assignment is tenant-wide.

## Events and projections

A changed grant advances the target tenant's durable static-intent generation
and publishes the existing effective-policy revision event for the same tenant.
Request admission uses the live policy. Settings and customer intent remain
available through the appropriate owner views.

## Failure semantics

Unknown or ambiguous installation evidence grants no Root administration.
Root writes fence the active tenant, actor and direct session through Auth and
revalidate current SuperAdmin membership through RBAC in the owner transaction.
The session and request deadlines are checked again before commit or receipt
replay. A transient authorization failure rolls back the write and preserves
the original request identity for a retry with current authority.
A stale grant revision is a conflict. Retry with the original identity
when the commit outcome is unknown.

## Migration and cutover

Existing installations can establish Root from one unambiguous completed
Installer identity. Explicitly provisioned single-tenant deployments keep
their configured routing when Installer evidence is absent. Existing and new
native associations inherit allowance unless explicitly denied. A return to
fixed routing is rejected while another tenant exists.

## Alternatives considered

Inferring Root from tenant order or a slug gives mutable state administrative
authority. A separate module registry duplicates composition. Rewriting
enablement on grant removal loses the tenant's choice.

## Verification

Verify fixed routing, profile transition with the same UUID, protection from
suspension and deletion, current scope and membership, and a two-tenant grant
withdrawal with replay and stale revision tests on the owner boundary.

## Consequences

Root administration uses the same owner operations as the host composition.
The serving host must reconcile deployment selection before admitting new
customers. The Admin workspace and multi-replica rollout checks stay in the
Tenant implementation plan.
