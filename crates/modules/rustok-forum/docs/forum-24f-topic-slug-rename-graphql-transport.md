# FORUM-24F topic slug rename GraphQL transport

`renameForumTopicSlug(topicId, input)` accepts the topic ID and an input
containing the existing translation locale and new slug. The resolver checks
that Forum is enabled and the caller has `forum_topics:update`. It derives
`StorageScope` from the authenticated request and invokes the configured
`TopicService::rename_slug` with the caller's permissions.

The response exposes the previous path, current canonical descriptor and
alias ID. A normalized replay returns `changed: false` and `aliasId: null`.
The [owner](./forum-24d-topic-slug-rename-owner.md) governs the write and maps
route conflicts through the Forum error contract.

See the [transport contract](../contracts/forum-topic-slug-rename-graphql-transport.json).
