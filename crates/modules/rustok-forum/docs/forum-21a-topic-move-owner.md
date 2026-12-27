# FORUM-21A topic move owner

The [owner contract](../contracts/forum-topic-move-owner.json) has status
`source_ready_maintainer_execution_pending`. SQLite and PostgreSQL runtime verification remains pending.

## Idempotency contract

The authenticated GraphQL request supplies the admitted `StorageScope` when
constructing `ForumTopicMoveService`. The manager command accepts `topicId`
and `input`. An exact replay reads the immutable receipt and its event from
the same storage binding. A different topic, destination, actor or normalized
reason for an existing operation ID produces a conflict.

## One atomic owner transaction

The command acquires the receipt lock before checking for replay. A new move
locks the category hierarchy, counter scopes, live topic, category rows and
solution key in that order. It checks the actual published-reply count and
the selected Taxonomy provider's lifecycle and audience rules. It changes
the category and transfers both categories' counters under those locks.

## Semantic event and projection invalidation

The category change, counter transfer, `forum.topic.moved` journal event,
receipt and outbox invalidations commit together. Search receives the topic,
source category and target category invalidations in that order.

## Persistence guards

The platform supplies the physical partition to receipt reads and inserts.
The receipt model contains only command data. The database binds topic,
categories and actor to the partition and enforces immutable receipt rows.

## Regression coverage

The SQLite fixture covers atomic moves, exact replay, foreign-scope replay
rejection and archived and foreign destinations.

## Search category scope

The [LINK-FORUM-03 scenario](../contracts/forum-search-link-forum-03-topic-move-proof.json)
traces revisions 1 through 7 from category, topic and reply creation through
the three move invalidations. The source category search loses the moved discussion
and the target category search returns the same topic and reply. An exact
replay leaves the Search inbox and owner revision unchanged.
