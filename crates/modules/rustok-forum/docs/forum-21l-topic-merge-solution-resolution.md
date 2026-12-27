# forum 21l topic merge solution resolution

Status: source-ready / unvalidated.

This owner note records the source boundary checked by `verify-forum-topic-merge-solution-policy.mjs`. It is a maintainer handoff, not evidence of execution: tests, Cargo, formatting, and CI were not run by the implementation agent, and runtime execution or evidence admission remains maintainer-owned.

## Source contract

The GraphQL merge commands require `forum_topics:manage` in the routed scope.
The merge transaction reads and writes the resolution audit through its
`StorageScope`. It installs the winning solution after moving the replies,
then adjusts the losing author's count against the final solution rows.

- Owner note for `forum 21l topic merge solution resolution`.
- Verifier: `scripts/verify/verify-forum-topic-merge-solution-policy.mjs`.

## Maintainer boundary

- Source markers and contract paths below are retained for maintainer review only.
- No runtime result, migration application, or admission decision is claimed here.
- # FORUM-21H topic merge accepted-solution policy
- FORUM-21L
- ## Explicit competing-solution resolution
- ## Append-only resolution audit
- schema version 1
- No command above was run by the implementation agent
- # FORUM-21L competing accepted-solution resolution
- merge_topic_resolving_solution
- mergeForumTopicResolvingSolution
- forum_topic_merge_solution_resolutions
- Resolution audit ledger
- `source_ready_maintainer_execution_pending`
- forum.topic.merged / schema version 1
- append-only
- FORUM_TOPIC_MERGE_OPERATION_CONFLICT
- FORUM-21` entry remains `planned`
- [FORUM-21L competing solution resolution]
