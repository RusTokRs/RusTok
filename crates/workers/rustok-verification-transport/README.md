# rustok-verification-transport

This support crate provides the typed gRPC adapters for the owner-owned
`rustok_modules::TrustVerifier` and isolated private `ArtifactRegistry` ports.
The two services run on separate deployment listeners and do not share
credentials or authorization. It contains protobuf framing, the
host-side client adapter, and the worker-side server adapter.

`rustok-modules` owns admission and the policy decision. The verification
worker owns Cosign, provenance, SBOM tooling, and its credentials. A transport
failure returns an error through the port; module installation therefore fails
closed and never falls back to local verification. The owner client bounds
connection and each RPC, and readiness does not wait behind stalled verification. Invalid-request or policy rejection is distinct from an unavailable verifier; worker diagnostics are not forwarded verbatim.

See [docs](docs/README.md) and the [control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).
