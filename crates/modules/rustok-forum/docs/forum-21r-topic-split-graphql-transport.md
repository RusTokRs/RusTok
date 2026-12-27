# FORUM-21R topic split GraphQL transport

`splitForumTopicReplies` accepts `sourceTopicId` and `input`. The resolver
checks `forum_topics:manage` and calls `ForumTopicSplitService::split_selected_replies`
with the `StorageScope` admitted from the authenticated request. It returns the
immutable owner receipt for the `forum.topic.split` operation, including on an
exact replay.

The [transport contract](../contracts/forum-topic-split-graphql-transport.json)
has status `source_ready_maintainer_execution_pending` until runtime verification.
