# rustok-search-ports

Search owns the transport- and storage-independent projection document, page,
refresh scope, and input bounds here. A source can construct projection data
without Core, SeaORM, the Search engine, or workspace patches.

The embedded source factory, registry, and transaction-aware reads remain in
the host adapter (`rustok_core::search_projection`). The projection data does
not grant public admission: the host still applies tenant, channel, and live
publication policy at query time. This package is not a module installer.
