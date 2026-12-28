# FORUM-21S bounded reply-range move owner

The [owner contract](../contracts/forum-reply-range-move-owner.json) has status
`source_ready_maintainer_execution_pending`.

The command selects all replies between two occupied inclusive source positions.
A selected reply whose parent remains outside the range is detached. Internal
parent links are preserved, and an unselected child may not remain in source
when its parent moves. The source topic retains a reply. The target appends at
its persisted `next_reply_position` watermark and advances it to at least
`target_end_position + 1`. Reply IDs and their associated records retain their
identity.

Both topics must agree on effective visibility, reply creation and channel
access. A moved accepted solution retains its marker and follows a reply only
if the destination is unsolved. A competing solution returns
`FORUM_TOPIC_REPLY_RANGE_MOVE_SOLUTION_CONFLICT`.

The service binds `StorageScope` at construction. Moves, counters, immutable
receipt, batch audit and `forum.topic.reply_range_moved` commit together. An
exact replay uses the same binding to check the audit count and semantic event
and returns the persisted result, including its stored timestamp.
