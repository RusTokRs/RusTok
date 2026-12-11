# rustok-profiles-ports

Profiles owns these public boundaries. Consumers link the contracts without
depending on Profiles persistence or its provider implementations.

- `ProfileSummaryReader` supplies audience-aware batch presentation and
  the shared GraphQL summary types. The host selects the implementation.
- `normalize_profile_handle` owns the canonical handle grammar and reserved
  names. Profiles writes and cross-module input parsing use the same contract.
- `ProfileMentionReader` returns only the exact tenant, user and normalized
  handle for eligible mentions. The Profiles owner admits active public or
  authenticated profiles; other targets are omitted. A mention identity is
  neither a presentation grant nor authority to deliver a notification.

Server consumers opt into the `transactions` feature for
`ProfileMentionTransactionReader`. It rechecks identity, status and visibility
on the caller's write transaction and must not fall back to a pool connection.
The default presentation and handle contracts remain independent of SeaORM.
