# FORUM-24D topic slug rename owner

`TopicService::rename_slug` takes the admitted `StorageScope`, topic ID,
security context and localized slug input. The command locks the topic before
checking ownership, archived state and the author edit window.

The route service uses the same binding to lock the translation and check
current and historical route claims. It records the previous path as an
immutable redirect with reason `Topic slug changed`, updates the canonical
slug and commits with the topic projection invalidation. Route resolution
continues to follow merges and resolves deleted topics as gone.

An exact normalized replay returns the current canonical descriptor with
`changed = false` and `aliasId = null`. It creates no alias or projection
invalidation.

See the [owner contract](../contracts/forum-topic-slug-rename-owner.json)
and the [SQLite regression](../tests/topic_slug_rename_sqlite.rs).
Runtime verification of the storage-bound command is pending.
