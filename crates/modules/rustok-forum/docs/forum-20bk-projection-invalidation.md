# Forum owner-transactional projection invalidation

## Owner and current runtime contract

`src/services/projection_invalidation.rs` owns Forum projection invalidation.
Canonical category, topic, reply and moderation mutations invoke this owner in the
same owner transaction as their source changes. Transports do not publish a second
invalidation or infer successful writes from client state.

The root event is `rustok_events::DomainEvent::ReindexRequested`, whose registered
event type is `index.reindex_requested` (not `search.reindex_requested`). Existing
targets are unchanged:

- **Full Forum scope** (`forum`, no target ID): category copy, hierarchy, lifecycle
  and inherited audience/visibility changes can affect descendants.
- **Category target** (`forum_category`, category ID): topic and public-reply counts.
- **Topic target** (`forum_topic`, topic ID): content, translations, tags, channels,
  lock/solution/local audience state and child reply lifecycle/content.

Topic-target processing rebuilds the atomic Forum scope so topic and child reply
projections remain aligned; a target does not authorize a Search disclosure.
Search retains its own exact audience eligibility boundary.

## Persistence and delivery

The Forum Search projection driver uses PostgreSQL. The owner publishes its root
and typed invalidation events through the Events publisher selected by the host.
The typed event's causation ID references the root envelope. The revision ledger
records that same root ID in the owner transaction. See the
[versioned publisher contract](./forum-23b2g2b3b2-versioned-invalidation-publisher.md).

On SQLite the PostgreSQL-only Search paths perform root event validation only. Owners that already publish root invalidations
on SQLite continue to use the selected publisher for those events.

Delivery is at-least-once. Duplicate invalidations are allowed; consumers must
remain idempotent. Source writes, projection events and owner revision allocation
must roll back together if publication fails.

## Composition and downstream boundaries

Current implementations live in `category.rs`, `category_command.rs`,
`category_lifecycle.rs`, `category_audience_owner.rs`, `topic_audience.rs`,
`topic.rs`, `reply.rs`, their public owner facades and `moderation_owner.rs`.
`services/mod.rs` declares these modules; retired `*_inline.rs` and category
`*_owner.rs` include layouts are not alternative implementations.

FORUM-20BL owns visibility-scoped bulk reads. The subsequent scope-preserving
rebuild and approved-reply contracts are linked by
[`forum-projection-invalidation.json`](../contracts/forum-projection-invalidation.json).
Invalidation never replaces those read/visibility checks.

## Verification and limits

Run `node scripts/verify/verify-forum-projection-invalidation.mjs` for the bounded
source/composition contract and `node --test scripts/verify/verify-forum-projection-invalidation.test.mjs`
for positive and negative verifier fixtures. These are not runtime evidence.

The owner crate test used a PostgreSQL database without `sys_events`. A
transactional recording transport verified that the legacy event, its typed
successor and the revision commit together. A forced error on the successor
rolled back the first event and revision allocation. Deployment delivery through
Iggy and Search consumer recovery remain separate verification gates.
