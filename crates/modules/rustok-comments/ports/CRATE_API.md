# rustok-comments-ports / CRATE_API

## Public surface

`CommentsThreadPort`, typed comment/thread DTOs, `CommentRecoveryCommand`, `CommentRecoveryOutcome`, moderation rejection codes. Read and write context/error use `rustok_api::PortContext` and `PortError`.

The provider validates tenant, actor, claims, deadlines and request identity; the caller receives the selected owner implementation via host composition. All public read implementations supply only approved live comments. Writes retain revision and command receipt semantics. No provider is constructed by this package and no storage driver is enabled.

See the [Comments owner contract](../CRATE_API.md) for operation semantics.
