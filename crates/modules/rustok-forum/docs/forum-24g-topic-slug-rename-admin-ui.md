# FORUM-24G topic slug rename admin UI

Leptos mounts `/modules/forum/rename-slug`. Next Admin mounts
`/dashboard/forum/rename-slug` and sends the expected session to the
GraphQL gateway. Both send `renameForumTopicSlug` with the topic ID and
localized input. The backend requires `forum_topics:update` and derives
the storage binding from the authenticated request.

The workspace presents the previous and canonical paths, the returned alias
ID and the owner's change status. It refreshes topic candidates after an
acknowledged command. Browser verification of the storage-bound command
is pending.

See the [admin contract](../contracts/forum-topic-slug-rename-admin-ui.json).
