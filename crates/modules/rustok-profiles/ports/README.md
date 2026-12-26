# rustok-profiles-ports

Profiles owns these public boundaries. Consumers link the contracts without
depending on Profiles persistence or its provider implementations.

- `ProfileSummaryReader` supplies audience-aware batch presentation and
  the shared GraphQL summary types. The host selects the implementation.
- `normalize_profile_handle` owns the canonical handle grammar and reserved
  names. Profiles writes and cross-module input parsing use the same contract.
- `ProfileMentionReader` returns only the original binding, user and normalized
  handle for eligible mentions. The Profiles owner admits active public or
  authenticated profiles; other targets are omitted. A mention identity is
  neither a presentation grant nor authority to deliver a notification.

The Rust summary and mention readers take `rustok_api::StorageScope`.
Only trusted composition translates an admitted project into that binding.
Consumers verify mention results against the original operation. The
contracts expose no database connection or ORM. The
native `ProfileMentionTransactionReader` lives in the Profiles owner runtime;
Forum declares its outgoing transaction participant and Distribution binds
it to that owner. The native recheck holds the matching rows in the caller’s
transaction until settlement, without a pool-connection fallback. It is not
a portable port or remote transaction contract.
