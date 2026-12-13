# rustok-search-ports

Search owns the transport- and storage-independent projection document, page,
refresh scope, and input bounds here. A source can construct projection data
without Core, SeaORM, the Search engine, or workspace patches.

The default feature set has no host dependencies. Native providers inside the
same server enable `features = ["embedded"]` and import registration and
source factories from `rustok_search_ports::embedded`. That adapter uses the
host's Core runtime extensions and SeaORM transaction; there is no Search
registry or re-export in Core. The projection data does
not grant public admission: the host still applies tenant, channel, and live
publication policy at query time. This package is not a module installer.
