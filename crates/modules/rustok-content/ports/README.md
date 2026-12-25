# rustok-content-ports

The canonical route read contract is selected by the host. Actual Blog and
Forum owners remain responsible for their routes and redirects; the existing
content orchestration resolver dispatches to those owners and never falls
back after an owner error. Consumers use this portable package, not the
Content runtime or owner tables. Requests and returned route paths are
bounded, exact and relative; missing targets return `None`, while provider
failures are typed `PortError` values.
