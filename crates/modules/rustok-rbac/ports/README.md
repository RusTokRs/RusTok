# rustok-rbac-ports

This package is the consumer-facing Rust boundary for `rbac.permission_decision.v1`.
It exposes the decision port, its request and response, and the shared call
context and error type. It does not depend on the RBAC engine, Core, or SeaORM.
Hosts own provider selection and supply authenticated context. Consumers
receive the port; they do not construct the grant resolver.

V1 checks the existing platform permission vocabulary. It does not register
or grant permissions, and it does not evaluate native module-defined keys or
artifact grants. A key that is not in the built-in vocabulary remains unmatched.
