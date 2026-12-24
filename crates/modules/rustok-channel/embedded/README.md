# rustok-channel-embedded

Owner-controlled native implementation of `ActiveChannelSelectionPort`.
A co-located composition root selects this narrow reader against the migrated
Channel schema. It does not install the Channel service, its migrations, write
participants or Events runtime. Both the Channel owner factory and standalone
read-only Pricing composition use the same implementation. Consumers depend on
the portable port; base and gRPC client contracts do not depend on this adapter.

PostgreSQL uses the published Channel active-selector relation with its
selected-schema guard. SQLite supports the same tenant/activity identity
projection for native tests. There is no independent remote Channel transport
or cross-database consistency guarantee in this profile.
