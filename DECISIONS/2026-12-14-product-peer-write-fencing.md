# Product peer-write fencing across admin clients

- Date: 2026-12-14
- Decision status: Accepted
- Implementation status: In progress
- Owners: Product admin (Leptos and Next.js)
- Extends: [Fly save-attempt correlation and peer-write fencing](./2026-11-24-fly-save-attempt-correlation-and-peer-write-fencing.md)
- Supersedes: None
- Superseded by: None

## Context

The Product document, Media, Variant, Axes and catalog lifecycle journals are
separate caller-recovery records. Leptos retains per-tab sessionStorage records;
Next.js uses its own browser journals. A new tab or the other admin client cannot
inspect the first client's in-flight document draft. The Product owner already
requires an expected revision for document updates, but an already-open stale
editor otherwise learns about a peer write only when it next submits.

## Decision

Leptos and Next.js share one same-origin BroadcastChannel protocol:
`rustok:product-writes:v1`. A confirmed Product journal transition publishes
the affected Product identity. A matching already-open peer editor fences new
writes and asks the owner to reload the authoritative Product before editing
again. Explicit recovery of an already-pending immutable request remains
available.

Messages are strict objects with exactly `kind`, `tenantId`, `actorId`,
`productId` and `senderId`; identifiers are UUID-shaped and the serialized
message is bounded to 1024 bytes. A per-tab
`__rustokProductWriteTabId` is shared by Leptos and Next adapters in that
browser document so same-tab notifications are ignored. Request bodies, user
content, idempotency keys, tokens and receipts are never broadcast.

## Sources of truth and ownership

- The Product owner and its persisted aggregate revision remain authoritative.
- Product document writes carry an expected revision; the owner compare-and-swap
  decides whether a stale update is accepted or rejected.
- Existing Leptos sessionStorage and Next.js localStorage journals remain the
  caller-recovery records. BroadcastChannel is an ephemeral notification only.
- The Product admin package owns the shared message contract and both clients
  implement the same strict identity envelope.
- The message is not a second Product state store, lock, lease or receipt system.

## Invariants

- Only a newly confirmed Product journal transition publishes a peer message.
- Pending, rejected and attribute-definition-only transitions do not publish.
- A message fences only an editor with the same tenant, actor and Product.
- A peer conflict blocks new writes until a reload; it never silently rebases
  the local draft onto a newer revision.
- A missed or unavailable notification cannot override the Product owner's
  revision check.

### Allowed states

An editor may be current, or it may be marked as changed by a peer. In the latter
state, it may inspect its existing pending recovery record and replay that exact
immutable request, but it may not create a new Product write until reload.

### Forbidden states

A peer message must not mutate Product fields, revise a local draft, acknowledge
an owner command, clear a pending journal, or authorize a retry with a new key.
A message for another tenant, actor, Product or sender identity is ignored.

## Non-goals

This protocol does not implement collaborative editing, automatic merge,
cross-device presence, server-side mutual exclusion, cross-origin coordination,
a durable event bus, or coordination for unjournaled optional-module operations.

## Data, transaction, and concurrency boundary

No database schema, persisted server record, transaction or new idempotency
contract is introduced. Existing caller journals continue to persist exact
requests and keys before owner IO. Product document updates continue to use the
owner's expected-revision compare-and-swap. Catalog lifecycle status/delete
operations remain separate owner commands; the peer message fences open editors
after a confirmed operation but does not add a server-side expected-revision
precondition to deletion. The BroadcastChannel notification is advisory and is
never part of owner transaction correctness.

## Context dimensions

Tenant ID, actor ID and Product ID are required message scope. Locale is not
included because the notification concerns the Product aggregate, not a
localized representation. Sender ID is a browser-document identity, not an
authenticated principal. Authentication and authorization remain enforced by
the owner transport on every command.

## Events and projections

BroadcastChannel carries a transient peer-write notice only. There is no outbox,
replay queue, persisted projection, rebuild or reconciliation process. A tab
that opens after a write loads the authoritative Product normally. A tab that
misses a message remains protected by the owner revision check for document
updates.

## Failure semantics

If BroadcastChannel is unavailable, a message is malformed, or a tab misses a
notice, the editor does not infer a peer conflict from missing data. The Product
owner's revision compare-and-swap remains the correctness boundary for document
updates. When a matching message is received, the editor fails closed for new
writes and offers an explicit reload. Pending exact-request recovery remains
available; it is not converted into a fresh write.

## Migration and cutover

No stored journal format or backend API changes. Updated Leptos and Next clients
adopt the shared protocol together. Old client builds do not participate in peer
notifications; owner revision checks remain active for Product document updates.
No localStorage migration or copying of per-tab request bodies is performed.

## Alternatives considered

- **Shared localStorage journals:** rejected because this would merge caller
  recovery ownership across tabs and expose request bodies beyond the existing
  per-tab sessionStorage boundary.
- **Broadcast full requests or receipts:** rejected because messages need only
  identify the Product that changed and must not carry user content or secrets.
- **Server-side locks or leases:** deferred because they require a new persisted
  owner contract and recovery semantics; the existing Product revision CAS is
  already authoritative for document updates.
- **No peer notification:** rejected because a stale open editor would only
  discover the conflict after submitting a new command.

## Verification

Pure Rust and Next.js regressions cover strict message identity, same-tab
suppression, cross-tab fencing and confirmed-only publication. Required runtime
evidence includes Cargo tests/checks, Next.js typecheck and package tests, and a
browser test with two tabs showing that one confirmed write fences the other
editor while stale document writes are rejected by the owner revision CAS.

## Consequences

The user receives an early, explicit stale-editor warning instead of silently
continuing from an outdated Product view. The protocol adds no server state and
does not change the caller journals. It is advisory and same-origin only; delete
still lacks an expected-revision precondition, and cross-device concurrency for
lifecycle operations remains outside this decision.
