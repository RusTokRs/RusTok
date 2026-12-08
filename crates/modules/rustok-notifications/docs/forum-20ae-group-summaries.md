# forum-20ae-group-summaries

Status: source-ready / unvalidated.

This owner note records the Forum/Notifications source boundary only; runtime execution and compiled verification remain maintainer-owned.

Tests, Cargo, formatting, and CI were not run by the implementation agent.

## Source contract

- # FORUM-20AE bounded notification group summaries
- NotificationInboxGroupSummaryService
- item_count
- unread_count
- latest_item
- idx_notifications_group_summary
- tests/inbox_group_summary_sqlite.rs

2026-12-08 privacy correction: the earlier stored counts and raw public cursor are
superseded. Each contributing row is reauthorized, ordering and cursor follow
the latest visible member, and hidden-only groups do not influence lookahead.
The bounded raw candidate scan is internal. Storefront timeout or policy
dependency failure returns no partial page. Runtime verification remains pending.
