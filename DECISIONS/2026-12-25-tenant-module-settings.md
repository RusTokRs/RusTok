# Tenant module assignment and owner-managed settings

- Date: 2026-12-25
- Decision status: Rejected
- Implementation status: Not applicable
- Owners: Tenant, Modules, native module owners, Auth, RBAC, Installer and Admin hosts
- Extends: [Settings architecture](./2026-09-22-platform-module-settings-architecture.md), [Lifecycle revision](./2026-08-20-static-module-lifecycle-revision.md), [Module policy](./2026-07-22-effective-module-policy-decision.md), [Tenant selection](./2026-07-17-typed-tenant-resolution.md), [FBA owner ports](./2026-11-11-canonical-fba-owner-ports.md)
- Supersedes: None
- Superseded by: None

Root Tenant and native module grants have been accepted separately in the
[Root Tenant and native module grants decision](./2026-12-25-root-tenant-module-grants.md).

## Decision

On 2026-12-26, the platform-wide split of native settings storage was
rejected. The existing settings and lifecycle ADRs remain authoritative.
Tenant management and module grants reuse the existing platform contracts.
A native module such as Blog retains its schema, domain behavior and scoped
settings reader.
Keeping the Modules transaction preserves the shared revision, exact
operation receipts and atomic lifecycle changes during a tenant-profile rollout.
A supported independent operation that needs policy data in its own
transaction can propose a change to that specific contract with evidence.

The remainder records the original proposal.

## Context

Modules currently commits native settings and enablement under one lifecycle
claim. An independent service may need a policy value in its own database
transaction. The existing reader cannot carry that transaction across processes.
The same installation also needs to restrict which optional modules a customer
can enable, without creating another registry or a new administrator role.

## Original proposal

Share schema and validation code in a foundation library. Each native owner
persists its own settings and applies its own business rules. Tenant presents
the assignment controls. Modules remains the sole writer of grants, enablement
and effective module policy through its published operations.

This proposal requires partial replacement of the two linked settings and
lifecycle decisions for native value storage, revision and receipt ownership.
Their existing transaction rules remain authoritative.

## Sources of truth and ownership

| Fact | Authority |
| --- | --- |
| Root Tenant | One stable installation binding to an ordinary active tenant UUID. Installer establishes it through Tenant. |
| Who may administer tenants | Current Auth session and RBAC SuperAdmin membership in that Root Tenant, checked by Tenant for each management command. |
| Registered, installed and usable modules | Existing composition, registry and effective policy contracts. Tenant displays their scoped results. |
| Optional module grant and customer choice | Modules owns one tenant/module association. Proposed `allowed` limits the existing nullable `enabled` intent. |
| Native settings | The declaring owner stores the admitted document or typed fields, exact localized values, schema identity, revision and update receipts. |

## Invariants

- The installation has one protected Root Tenant. Its data follows ordinary
  tenant isolation. No customer can create a nested tenant.
- A Root management operation targets an explicit tenant. It confers no
  general host credential, right to read customer content or right to execute
  a package. Keep operator endpoints under their existing host authority.
- Ordinary roles, an asserted tenant ID or a cached navigation entry cannot
  establish Root management authority. Revoking membership invalidates access.
- A module must satisfy composition, grant, intent, effective policy, settings
  readiness and actor authorization. Core membership follows the preset decision.
  A cached setting or a saved preference cannot grant execution.

## Non-goals

No new Core service, global settings store, administrator type, billing system
or second registry. Dynamic artifacts keep their existing scoped installation,
settings instance and sandbox contracts.

## Data, transaction, and concurrency boundary

Modules serializes grants and toggles per tenant and module. The settings
owner serializes edits against its own revision. Both require authenticated
commands, compare-and-set and durable replay under one operation identity.
Each owner commits its changes, receipts and required events together.

Start with co-located participants. Keep the lifecycle claim through validation
and hooks. Bind activation to the exact release, policy revision, settings
revision and schema digest. Prevent conflicting edits from validation through
commit. A separate service may participate only after an equivalent protocol
has proved admission, withdrawal, interruption recovery and stale-work rejection.
A successful read followed by a remote toggle cannot provide that guarantee.

## Context dimensions

Bind the acting tenant, actor, current authority, target tenant, module identity
and trace separately. Restrict provider access to the selected operation.
Channel and locale affect only declared settings. Time zone and currency
follow the consuming owner where applicable.

## Events and projections

Include grant changes in Modules policy revisions. Each native owner issues
content-free settings changes and invalidates affected projections after
commit. Consumers must reconcile missed delivery against that owner. A settings
edit alone cannot substitute for a grant transition.

## Failure semantics

Unknown Root identity blocks management. Lost authorization, missing readiness
or ambiguous completion blocks new activation. Reconcile the original receipt
before retrying. Preserve retained values on disable and removal. Destructive
cleanup remains a separate, authorized owner operation.

## Migration and cutover

Before acceptance, review the Root authorization path, grant defaults for
existing and new installations, the shared transaction boundary and the exact
supersession scope. At acceptance update the decision registry and affected
contracts together. During migration keep one writer per owner and a recoverable
checkpoint. Follow the [settings plan](../docs/architecture/settings.md#settings-implementation-plan)
for data reconciliation, rollout and cleanup.

## Alternatives considered

A central Settings service adds a remote dependency for local policy reads.
Independent handwritten validators risk different interpretations of the same
manifest. A second Tenant catalog would duplicate registration and grant state.

## Verification

Prove Root and customer isolation, grant withdrawal, conflicting settings
edits, crash recovery, schema upgrades, replay, both Admin clients and equal
behavior under each claimed FBA profile. Inject failures before and after
activation. Verify that an unaffected tenant continues serving.

## Consequences

Local domain operations can read their policy in the owner transaction.
Every converted owner must supply migration and lifecycle evidence. Existing
cross-owner transactions remain co-located until their replacement is proven.
