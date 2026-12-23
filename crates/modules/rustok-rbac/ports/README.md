# rustok-rbac-ports

This package is the consumer-facing Rust boundary for `rbac.permission_decision`.
It exposes the decision port, its request and response, and the shared call
context and error type. The default contract does not depend on the RBAC engine, Core, or SeaORM.
Native host registration tests belong to the owner; the portable package
contains no direct storage or migration dependency, even for tests.
Hosts own provider selection and supply authenticated context. The host supplies
the admitted effective permission claims in `PortContext.claims`, already
narrowed by the original credential and tenant module availability; the provider
intersects those claims with current relation authority. Empty claims grant
nothing. The provider enforces the read deadline, capped at 30 seconds.
Decisions remain observations, not commit-time revocation fences. Consumers
receive the port; they do not construct the grant resolver.

The platform decision port checks the built-in permission vocabulary. It does not register
or grant permissions, and it does not evaluate native module-defined keys or
artifact grants. A key that is not in the built-in vocabulary remains unmatched.

## Native declarations

A trusted native module can enable the `embedded` feature and submit its action
names from `register_runtime_extensions` through
`embedded::NativePermissionDeclarations::register`. The host supplies the
registered module slug. For example, `partner_reports` declaring `approve`
produces `native:partner_reports:approve`. Action names are lowercase
ASCII words with optional digits and hyphen-separated segments. Duplicate
actions or a second list from the same module fail registration.

This collects declarations only. A declaration is not a tenant grant, and
these keys are evaluated only by the native decision port, not by the platform permission decision port or artifact grants.
The default consumer feature set still does not depend on Core.


## Native decisions

The composed server supplies a `NativePermissionDecisionHandle` in typed host
runtime data. Native modules give it only a `NativePermissionKey`. Use it
while executing an authenticated direct request; a background worker, service
credential or delegated user cannot acquire a native grant through this port.
An undeclared or disabled module never authorizes a grant. The handle reports a
point-in-time observation, not a commit-time write fence. Denial or unavailable
authority must never fall back to a legacy or wildcard check.
