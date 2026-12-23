# rustok-comments-ports

Published, transport-neutral Comments owner contract for native consumers.
Depends on the base `rustok-api`, not the Comments owner runtime or database.

- `CommentsThreadPort` exposes authenticated thread reads, mandatory approved-only public reads, durable comment/thread writes and read-only receipt recovery.
- DTOs, moderation outcome codes, revision semantics and serde wire names remain the same as the former owner facade.
- A host selects the provider. The owner package re-exports these exact types for source compatibility with the existing embedded and TCP adapters.
- ORM enums, entities, migrations, event publication and idempotency admission are owner implementation details. This package does not certify an independent deployment.

Build with `cargo check -p rustok-comments-ports --no-default-features`.
