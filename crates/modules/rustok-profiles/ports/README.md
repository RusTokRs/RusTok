# rustok-profiles-ports

Profiles owns the audience-aware batch reader, its DTOs, and the shared GraphQL
profile summary types. Consumers of this optional presentation contract do not
link the Profiles runtime or its dependencies. The host selects the owner
implementation; privacy and localized summary loading remain in Profiles.
