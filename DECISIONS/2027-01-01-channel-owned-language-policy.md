# Channel-owned language policy and transparent tenancy

- Date: 2027-01-01
- Decision status: Accepted
- Implementation status: In progress
- Owners: Channel, Platform, server runtime
- Extends: [Core Tenant and transparent application isolation](./2026-12-26-core-tenant-isolation.md), [Channel resolution pipeline](./2026-03-27-channel-resolution-pipeline-and-typed-policies.md), [Multilingual content contract](./2026-03-28-multilingual-content-contract.md)
- Supersedes: [Tenant and Channel language policy](./2026-12-25-channel-language-policy.md)
- Superseded by: None

## Context

Tenant models a multi-user/multi-project installation, not a language or
delivery surface. A single-project installation can have multiple independently
localized websites, stores, applications and API channels. Requiring Tenant
language configuration before Channel configuration creates an unnecessary
cross-owner authority and prevents an unchanged application from working
independently of the tenancy implementation. The previous decision made
Channel a subset of Tenant languages; the current native code still does so.

## Decision

Channel owns the canonical revisioned language policy for each delivery
channel: ordered enabled locale identities, one enabled default, and
configured fallback relationships. A locale can be enabled in one channel
and absent or disabled in another. No Tenant language whitelist, default,
revision or permission may admit, restrict or invalidate that configuration.
Language labels and supported syntax are vocabulary, not a second mutable
publication authority. The existence of a translation is neither language
activation nor publication permission.

## Sources of truth and ownership

Tenant owns isolated project identity, lifecycle and tenancy routing. It
must not depend on Channel. Channel does not resolve Tenant or require a
Tenant package/port for language policy. The host admits the storage scope
first, resolves the Channel and selects the appropriate language context.
The existing Core Tenant registration is unchanged by this decision; future
packaging changes must not require application changes. Preserve physical
namespace keys, referential constraints and parent admission until equivalent
platform isolation is proven.

## Context dimensions

- Channel resolution uses normalized request language preferences as input
  facts where necessary; it does not fetch a Tenant language policy to
  choose a channel. Negotiate the effective language once against the
  selected Channel's policy, without rerunning routing.
- Delivery and channel-scoped authoring use the selected exact Channel
  policy. Explicit authoring of a locale must be admitted under that policy,
  not silently translated to its default. Display fallback is separate.
- Channel-independent operations that merely store translations accept a
  canonical explicit runtime locale and enforce their own owner permissions;
  they do not acquire a publication grant or consult a Tenant whitelist.
  If an operation needs a channel-specific default or publication authority,
  require an admitted Channel. The host may select the configured default
  Channel, but never invent a channel or fallback on failed selection.
- Administration UI language is a host/principal presentation preference,
  not a publication grant. An editor operating across channels must select
  its intended channel for channel-scoped content; independent translation
  inventory remains owner-local.
- Application modules receive only the effective locale, exact authoring
  locale, fallback or validated neutral policy required by the operation.
  Reuse the portable rustok-api locale vocabulary. Remove mandatory
  Tenant-owned package edges and Tenant-backed language admission from
  Cart, Order, Flex and other application operations. A neutral contract
  backed exclusively by Tenant language storage is not the final cutover.

## Invariants

Channel policy is one explicit configuration per Channel, using the existing
owner-controlled settings aggregate where feasible. Validate canonical,
unique locale identities, nonempty enabled set, enabled default, bounded
fallbacks inside that set and revision. Reject invalid or cyclic fallback
configuration.

## Data, transaction, and concurrency boundary

Use the dedicated revision/CAS owner command and its existing
permissions, exact admitted namespace and Channel identity. Other settings
writes must preserve the dedicated member. When language admission is required
inside a borrowed shared write transaction, keep the authoritative policy
stable until commit using the owner transaction boundary; preserve existing
platform parent/Modules fences, lock order, receipts and awaited rollback.
Read-only snapshots do not grant transactional writes.

## Failure semantics

Withheld/foreign/stale providers and invalid/disabled languages fail before effects. Historical
per-locale values and operation receipts are retained; disabling a language
does not delete translations or invalidate exact historical replay.

## Events and projections

Channel policy changes invalidate Channel-owned language, routing and delivery
projections after the owner commit through existing durable generation/event
mechanisms. Independent channels do not change policy when one changes.
Bind cached policy and deferred WebSocket admission to exact Channel identity,
revision and generation; preserve bounded reads, deadlines, fail-closed
withdrawal and host/client parity. Tenant lifecycle can revoke project
admission independently, but Tenant language events are not a publication
authority.

## Migration and cutover

The former implementation owned language settings in Tenant and stored
optional inherited/subset policies in Channel. The owner cutover materializes existing effective
language sets, defaults and eligible fallback relationships into explicit
Channel configurations with one bounded, verified owner migration. Require
operator resolution of invalid/empty configurations instead of inventing
languages. Provision new channels with an explicit policy using the platform creation
seed, then allow the operator to replace it through the dedicated revisioned
command; the seed is not a fallback for missing stored policy. Preserve scope, revision safety and existing
localized records. Drain/rebind readers, writers, jobs and caches at the
matching release. Remove inheritance, Tenant language admission/read-write
paths, obsolete public schema fields and duplicate owner storage after all
affected consumers are migrated; do not ship two competing language
authorities or a permanent compatibility shim. Retain any necessary historical
migration/receipt data without allowing it to authorize fresh operations.

The [FBA implementation plan](../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover)
records the sequencing and verified runtime status. Do not mark the target
implemented until the owner, host, application and client boundaries agree.

## Alternatives considered

A Tenant-wide authoring whitelist plus Channel subsets couples unrelated
capabilities and creates two authorities. Merely renaming a Tenant port or
moving its trait to a shared crate hides rather than removes the dependency.
A module-local language registry duplicates policy and permits drift. The
selected Channel owner and neutral operation context avoid these problems.

## Non-goals

This decision does not change deployment packaging, tenancy routing or project
isolation, translation storage ownership, or user authorization semantics.
No target-specific language override or separate language registry is introduced.

## Verification

Exercise two channels in the same isolated project with disjoint and overlapping
language sets, distinct defaults and a script/region locale. Change one policy
without changing Tenant or the other channel. Verify channel-independent
authoring and channel-scoped denial, exact provider identity, missing selection,
CAS/concurrent edits, durable replay, rollback, cache/WS invalidation, URL and
hreflang selection, both UI stacks, HTTP/GraphQL and jobs. Prove that the locked
application dependency graph has no Tenant runtime or Tenant-port language
edges and that changing tenancy routing preserves the application contract.
Keep existing cross-project isolation tests; do not relax security or storage
constraints to achieve graph isolation.

## Consequences

Single- and multi-project installations use the same application contract.
Channels evolve independently; the host combines isolated project admission
with the selected language context without coupling the two owners.
