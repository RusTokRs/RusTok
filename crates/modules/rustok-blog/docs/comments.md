# Comments and moderation

Blog validates the visible post and calls the host-selected `CommentsThreadPort`.
Comments owns the thread, comment bodies, approval and revisions. When the owner
is unavailable or times out, the article remains readable. Both storefronts
withhold comment bodies and the reply composer. A degraded response carries
zero items and `cachedSnapshot=false`. A previously public body may already
have been moderated. [Storefront](../storefront/README.md)

## Moderating a comment

Record the target, current owner revision, actor, tenant, decision and command
UUID before dispatch. Both admin clients retain moderation commands in
IndexedDB and retry the exact request after an uncertain result. Ordinary post
creation and edit journals have tab lifetime. Read-only recovery can observe a
prior moderation command after target loss. A new command requires the live
target. Confirmed stale revision requires a new review. Receipts from another
actor and browser storage eviction limit recovery. [Admin](../admin/README.md)

## Repairing a count

A Comments event invalidates Blog's derived count. The handler reads the
current approved count from the owner port. The post's projection revision
fences stale reads even when the count stays unchanged. The delivery identity
deduplicates replay; the post business revision stays independent. Changes
and their reindex event share the transaction.

During the migration, stop old projection writers before enabling writers
that use the revision fence. Run the [bounded reconciliation command](../cli/README.md#reconcile-persisted-comment-counts)
for each tenant, retaining its cursor until the sweep finishes. Compare the
persisted count with Comments. The [plan](implementation-plan.md#comment-projection-causal-ordering)
tracks PostgreSQL concurrency, retention and removal of the temporary cache writer.
