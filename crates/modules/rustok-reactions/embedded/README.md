# rustok-reactions-embedded

Native-only registration and materialization of subject provider factories
against the existing host context and typed runtime extensions. Blog and Forum
register factories here; the host selects and materializes only the registered
providers when Reactions is selected. All identity, authorization and read/write
contracts come from `rustok-reactions-ports`.

This support package is not a module or a new authority. It uses the existing
host context (including database access for the producer's own state), so it
must not enter the portable ports graph. No Reactions runtime is imported.
