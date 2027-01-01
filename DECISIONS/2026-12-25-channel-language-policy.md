# Tenant and Channel language policy

- Date: 2026-12-25
- Decision status: Superseded
- Implementation status: Not applicable
- Owners: Tenant, Channel, server runtime
- Extends: [Channel resolution pipeline](./2026-03-27-channel-resolution-pipeline-and-typed-policies.md), [Multilingual content contract](./2026-03-28-multilingual-content-contract.md), [Contract-first Fluid Architecture](./2026-12-13-contract-first-fluid-architecture.md)
- Supersedes: None
- Superseded by: [Channel-owned language policy and transparent tenancy](./2027-01-01-channel-owned-language-policy.md)

## Context

Tenant currently owns available language identities; the public language query
formerly returned all enabled Tenant languages even when a Channel was
selected. A web site, store and mobile application need independent
publication language sets.

## Decision

Channel owns a revisioned, optional publication policy: inherited or an
explicitly ordered subset and default. Its default is final content fallback;
eligible Tenant fallback relationships are confined to the subset. All target
surfaces of a Channel inherit that policy. The admin language selector reads
the Tenant set; delivery language selection reads the selected Channel.

## Sources of truth and ownership

Tenant retains the canonical installed/enabled locale set, tenant-wide
authoring and default. Channel stores only publication configuration. The
host reads selected public owner ports and negotiates Tenant locale first
for Channel resolution predicates, then narrows delivery locale against
the selected Channel. It does not rerun Channel resolution after narrowing.

## Invariants

A configured subset is nonempty, ordered, unique and canonical (including
script and region), and its default belongs to that subset. The owner
validates a new policy against the selected Tenant-enabled snapshot. The
effective policy intersects configured locales with currently enabled
Tenant locales. If the configured default is disabled, the first remaining
configured locale is effective default; a wholly disabled subset is
unavailable, not inheritance. Re-enabling restores previous configuration.
Enabling a new Tenant locale never widens an explicit subset.

## Non-goals

Independent target overrides and new translation storage are not introduced.
A target requiring another set uses another Channel. This decision does not
grant edit, read or principal rights.

## Data, transaction, and concurrency boundary

Use a reserved typed member of the existing Channel settings document.
Legacy absence inherits; changing back to inheritance retains its revision.
Only the dedicated compare-and-swap owner operation may mutate the member.
Other settings edits preserve it. Validate exact tenant and Channel scope,
actor, deadline, expected revision and selected Tenant projection. The
Channel transaction holds the existing write fence, persists the change and
existing resolution invalidation without translation deletion. A concurrent
Tenant change cannot widen the effective subset; readers use current
selected Tenant projection. After an uncertain write, re-read revision
before retrying. No cross-owner transaction is claimed.

## Context dimensions

Tenant, Channel, authenticated actor, complete locale identity, revision and
deadline participate. A delivery host has a Channel-scoped request locale;
administrative authoring uses the Tenant-wide projection and normal
operation-specific permissions. The legacy request-local TenantContext fallback
field carries the effective delivery default after Channel selection; the
selected Tenant policy remains the only canonical Tenant default and authoring
source. Locale policy is not an authorization grant.

## Events and projections

Channel settings mutation uses existing resolution-generation invalidation
and optional Index refresh in the same transaction. Tenant locale generation
already invalidates Tenant projections. Disabled values remain retained.

## Failure semantics

Unavailable or contradictory selections fail closed. An explicit subset
does not fall back to inheritance. A stale edit requires a read before retry.

## Migration and cutover

Existing Channel rows without the reserved member inherit the Tenant
projection. No new table or rewrite of translations is required. The host
selects the new portable provider; admin uses the revisioned owner operation
rather than generic settings replacement.

## Alternatives considered

A second Tenant per language group would split data and permissions.
A locale list stored in each frontend client would duplicate source of truth
and permit drift. A new table is not needed for the bounded policy in an
existing owner-controlled settings aggregate.

## Verification

Test inheritance, three distinct channels, runtime locale addition,
disable/re-enable, canonical regional/script identities, stale revisions,
foreign tenancy, authorization, cache and HTTP/WebSocket/GraphQL behavior.
Keep unsupported mounted profiles and all-owner localization evidence
explicit in the Channel and Flex owner plans.

## Consequences

Operators can configure monolingual and multilingual delivery independently
without restricting tenant-wide authoring or deleting translations. Both
owner policy changes affect the effective delivery projection.

## HTTP resolution reuse

For ordinary HTTP delivery, the selected native Channel reader may consume
the already admitted Channel resolution, including its settings, instead of
selecting the same row again. This is a publication projection subject to the
existing Channel resolution lifetime and generation checks. The provider
must verify scope and active state, validate the policy, and intersect with
the current Tenant language set. Independent providers default to their own
read. Management reads and deferred WebSocket checks retain their current
authority reads. This introduces no separate cache or new event.

For anonymous HTTP GraphQL delivery on a fixed installation,
`siteLanguageSelection` projects the final request admission. The language
labels and the lazily read site-wide Channel URL preference share the
Tenant locale snapshot and its expiration. The Modules settings writer
emits `TenantUpdated` on commit, which invalidates this snapshot. A failed
preference read is retried. Target-specific URL overrides still require
the selected Channel owner. No labels from disabled languages or other
tenants may be served.
