# Product peer-write fencing across admin clients

- Date: 2026-12-14
- Decision status: Accepted
- Implementation status: Source integrated; runtime verification pending
- Owners: Product admin (Leptos and Next.js)

## Context

The Product document, Media, Variant, Axes and catalog lifecycle journals are
separate caller-recovery records. Leptos retains per-tab sessionStorage records;
Next.js uses its own browser journals. A new tab or the other admin client cannot
inspect the first client's in-flight document draft. The Product owner already
requires an expected revision for document updates, but a stale editor otherwise
learns about a peer write only when it next submits.

## Decision

1. Leptos and Next.js share the same origin-scoped BroadcastChannel name:
   `rustok:product-writes:v1`.
2. A message is a strict structured object with exactly `kind`,
   `tenantId`, `actorId`, `productId` and `senderId`. All identifiers are
   canonical UUID-shaped values. Messages are bounded to 1024 bytes. No request
   body, user content, idempotency key, token or receipt is broadcast.
3. Each browser document owns one shared `__rustokProductWriteTabId` UUID so
   Leptos and Next adapters in the same tab do not self-fence. A confirmed
   Product journal transition publishes the affected Product ID. Rejected,
   pending and attribute-definition-only transitions do not publish.
4. An already-open editor for the same tenant, actor and Product treats a
   matching message from another tab as a peer conflict, blocks new writes and
   asks the user to reload the authoritative Product. Explicit recovery of an
   already-pending immutable request remains available.
5. BroadcastChannel is advisory, not a lock, presence system, durable journal or
   transaction. It may be unavailable or a tab may miss a message. Product
   document writes continue to rely on the owner's expected-revision
   compare-and-swap; that owner check remains authoritative. No automatic merge
   or silent revision rebase is introduced.

## Scope and limitations

The protocol covers updated Leptos and Next.js Product admin clients on the same
origin and only the same tenant/actor/Product tuple. It does not coordinate
other origins, devices, actors, old client builds, storefront writes or
unjournaled optional-module operations. Catalog lifecycle status/delete
commands remain separate owner operations; the peer notice fences open editors
after a confirmed command but does not add a server-side expected-revision
precondition to deletion.

## Verification

Pure Rust and Next.js source regressions cover strict message identity,
same-tab suppression, cross-tab fencing and confirmed-only publication.
Cargo, TypeScript, browser and owner receipt execution must pass before this
decision is treated as runtime-certified.
