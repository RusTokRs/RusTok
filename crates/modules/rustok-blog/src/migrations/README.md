# Blog schema contribution

The installer and Blog runtime use the same schema in the `rustok-blog`
owner package. The installer selects `migrations` without default features;
`server` includes the same contribution. It preserves
Blog's migration identities and ordering without selecting its runtime or UI.
Uninstalling Blog does not roll back migrations or drop stored Blog data.

The forward scheduled-publish cursor migration adds a rebuildable worker-only
fairness table (global rotation and per-tenant continuations). Its downgrade
only discards scheduling hints; it does not change posts or published events.

## Consolidated baseline and backfill registry

The active owner plan starts with `m20261029_000001_create_blog_schema`,
which replaced 32 unpublished development steps with the canonical fresh
Blog schema, and then widens post translation columns through
`m20261030_000001_widen_blog_translation_columns`. The original locale
width step, temporary Blog-to-Taxonomy category binding and staged
category backfill are retired migration identities. They are not part
of the executable plan and must not be restored merely to satisfy a
stale backfill register.

The active [backfill register](../../../../../docs/migrations/backfill-contracts.json)
declares the consolidated bootstrap and width-only change without a data
backfill. The previous donor fixture targeted an intermediate schema
with Blog-local hierarchy, translations and a temporary binding table;
those structures are not created by the consolidated baseline.
The [historical contract and SQL fixture](https://github.com/RusTokRs/RusTok/blob/5ed698766e40aa72b05d697fddc9e914e125b034/docs/migrations/backfill-contracts.json#L270-L285)
remain inspectable in repository history, not in the executable CI input.
This is a correction of stale metadata only; no migration identity,
schema implementation, fixture evaluator, stored data or downgrade
contract is altered.
