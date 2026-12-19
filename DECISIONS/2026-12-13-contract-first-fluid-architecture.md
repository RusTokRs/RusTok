# Contract-First Fluid Architecture

- Date: 2026-12-13
- Decision status: Accepted
- Implementation status: In progress
- Owners: Platform architecture, capability owners, Modules, Distribution and application hosts
- Extends: [Canonical FBA owner ports](./2026-11-11-canonical-fba-owner-ports.md), [Runtime extensions](./2026-04-20-module-runtime-extensions-for-capabilities.md), [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
- Supersedes: None
- Superseded by: None

## Context

A contributor can implement an Index source in Rust today. That observation
alone says little about how a separately built supplier could obtain a
binding, publish changes, read an authorized result or survive an upgrade.
A host can also link two owners while a tenant has disabled one of them.
A single claim of "module support" hides all of these distinctions.

## Decision

Apply contract-first design across Fluid Backend Architecture (FBA) and
Fluid Frontend Architecture (FFA). Keep the modular monolith as the default.
Define each real cross-owner operation and its observable guarantees before
choosing its implementation, provider, transport and placement. Use ordinary
owner-local calls within one domain.

For an existing published extension point, a new provider must be able to
join the supported profile without supplier-specific edits to the owner,
shared platform code or handwritten Distribution wiring. Use the same
contract and conformance cases for built-in and independently authored
participants with equivalent trust and scope. Changing a supported
capability, granting new authority or adding a new protocol is separate
owner work. No profile gains a new permission through this decision.

## Sources of truth and ownership

| Decision | Authority |
| --- | --- |
| What an operation means | The owner publishes its inputs, results, errors, authority, consistency, limits, compatibility and behavior tests. The consumer names its required subset. |
| How data changes | The aggregate owner controls its schema, writes and migrations. A registered extension supplies only its declared contribution. |
| What can be installed | Modules applies package, trust, dependency and lifecycle policy. Verification workers supply evidence. Presets express selection intent. |
| What can run | The selected build and observed deployment determine availability. Distribution and hosts bind admitted implementations. FBA descriptors describe them. |
| What this caller can do | Trusted request context, effective module policy, scoped grants and owner authorization govern the operation. |
| What appears in clients | The surface owner defines behavior. Hosts compose supported native packages or admitted declarative contributions. |

Publish the narrowest sufficient contract. Document its consumer, supported
profiles and evidence in existing owner artifacts. A Rust export, manifest
entry or generated binding alone carries no stability or availability promise.

## Invariants

### Allowed states

- An installed release can be inactive. A ready provider can be disabled for
  a tenant. An enabled module can deny a specific operation.
- A required dependency can be an owner or a capability. The owner of a
  provider slot declares cardinality, selection, conflicts and absence
  semantics. Validate compatible dependencies and reject disallowed cycles
  and ambiguous bindings before admitting the dependent operation.
- Optional integrations may be absent. Preserve unrelated behavior. A
  binding alone adds no installation identity. See [AI and Order](./2026-12-12-ai-order-status-binding.md).
- A trusted build may select packages, generate composition and rebuild.
  A brokered guest uses explicitly admitted host calls. A remote provider
  needs verified identity and a supported operation profile.

### Forbidden states

No private SQL across owners, provider selection by incidental registration
order, implicit grants, arbitrary code hooks, hidden fallback to another
authority or loading untrusted native code as an isolated extension.
Never use a descriptor, process, successful build or UI control as proof
that an operation works through its consumer.

## Non-goals

This decision introduces no universal dispatcher, registry, SDK, manifest
fields, event family, public query endpoint or new deployment mode. It
neither promotes a readiness status nor schedules service extraction.
The [architecture overview](../docs/architecture/overview.md) explains the
model. Concrete interfaces remain subject to their respective owner decisions.

## Data, transaction, and concurrency boundary

No new persisted state. Keep existing database constraints, transaction
participants, revisions, idempotency and receipt identities. Distribution
may compose [published SQL projections](./2026-11-08-distribution-index-owner-read-contracts.md)
within their approved shared snapshot. Replacing this with sequential calls
requires evidence for the original consistency contract. Keep atomic writes
co-located until a replacement workflow has an explicit owner decision and
tested recovery. Revocation and concurrent cutover must respect existing
generation checks, leases, fences and lock ordering.

## Context dimensions

Authenticate the caller or peer and derive authority at the trusted boundary.
Carry the effective tenant, actor and delegation, channel, locale, policy,
trace, deadline and operation identity where applicable. Owners specify
time, currency and other result dimensions. Validate tenant enablement and
current rights independently of provider readiness. Handle in-flight work
under the owner's revocation rules.

## Events and projections

Named asynchronous effects use [Events](../docs/architecture/event-flow-contract.md).
Keep stable wire identity, validation, atomic capture and replay obligations.
Publication and effect completion have separate evidence. Cache, Search
and materialized Index data remain derived. Each owner defines freshness,
invalidation and recovery. Provider withdrawal cannot drop pending work.

## Failure semantics

Fail closed on missing required authority, incompatible contracts and stale
bindings. Bound time, resources, concurrency and retries. A timeout can
leave a command committed. Resolve it through its original identity before
retrying. Remove optional behavior only as documented. Report the affected
scope and reason without exposing secrets or denied data.

## Migration and cutover

Use one owner operation at a time. Identify actual consumers and dependencies,
move them to the contract and remove replaced internal paths together.
Preserve independently published wire and data commitments. Qualify upgrades,
drain, rollback or safe refusal and restore separately. Keep user data on
withdrawal. Use explicit reviewed retention and deletion procedures.

## Alternatives considered

A central dispatcher for every call would duplicate owner ports and put
local calls behind a new runtime dependency. Forcing every package through
the native path would give third-party code host privileges. A single
"remote ready" label would hide incomplete write and recovery coverage.

## Verification

Use the [shared verification guide](../docs/backend/module-backend-verification.md#external-contract-evidence)
and [unified plan](../docs/research/fluid-backend-architecture-unified-plan.md#contract-first-delivery).
Prove both adding an unknown package and supplying an existing slot.
Record the exact revision, build, selected profile, real consumer, denial,
upgrade, failure and withdrawal results. Keep unsupported scenarios visible.
Qualify each consumer path in its claimed profile. A shared provider
test can support multiple consumers. Each binding still needs its own
invocation evidence. Keep package inventory, layout checks and proven
business outcomes separate in the [migration measures](../docs/research/fluid-backend-architecture-unified-plan.md#how-to-measure-progress).

## Consequences

Owners must maintain behavior tests and compatibility commitments for the
interfaces they publish. This makes provider replacement testable and
keeps native calls inexpensive. Limited guest capabilities and remaining
manual integrations stay explicit migration work.
