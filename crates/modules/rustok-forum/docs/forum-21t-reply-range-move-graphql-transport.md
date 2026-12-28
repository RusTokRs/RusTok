# FORUM-21T reply-range move GraphQL transport

`moveForumTopicReplyRange` accepts `sourceTopicId` and `input`. The host admits
an authenticated `forum_topics:manage` actor and supplies `StorageScope` and
Taxonomy when wiring `ForumReplyRangeMoveService::move_reply_range`. The
mutation returns the immutable owner receipt for `forum.topic.reply_range_moved`.
Leptos and Next Admin submit explicit canonical reply positions through this
mutation.

The [transport contract](../contracts/forum-reply-range-move-graphql-transport.json)
has status `source_ready_maintainer_execution_pending` until runtime verification.
