# rustok-search-embedded

Search-owned native source factory and consistency contracts, registered in the
existing host module extensions. They use the caller's SeaORM transaction or
host database connection for owner-approved native projection reads. The same
selected provider registry and explicit public source declarations remain in
one place. This package is not a module and does not depend on the Search
engine. It cannot be used as portable visibility or audience admission proof.

Projection documents, page bounds, Product axis DTOs and public ranked query
contracts belong to [`rustok-search-ports`](../ports/README.md). Portable
producers do not link this package. Native providers and hosts opt into it
explicitly. No new transport, migration or deployment profile is introduced.
