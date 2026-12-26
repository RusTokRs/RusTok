# `rustok-verification-transport` API & Architecture Contract

## Role
Typed gRPC transport adapter for the RusToK trust verification port (`rustok_modules::TrustVerifier`). Bridges the module control plane with the isolated verification worker process over secure mTLS.

## Public surface
- `GrpcArtifactRegistry`: bounded mTLS streaming adapter implementing the owner's ArtifactRegistry port; no credential or remote filesystem path.
- `ArtifactPullGrpcService` / `ArtifactPullPeerPolicy` / `ArtifactPullRepository`: isolated peer/repository allowlist and bounded fetch streaming; separately deployed from the verifier.
- `GrpcTrustVerifier`: Control-plane client adapter implementing `rustok_modules::TrustVerifier` and `check_readiness()` probe.
- `VerificationGrpcService<V>`: Worker-side gRPC service adapter implementing `VerificationService` with `WorkerAdmission` rate limiting.
- `ClientTlsConfig`: Re-exported from `tonic::transport::ClientTlsConfig` for strict mTLS client connections.
- `proto`: Generated protobuf code for `rustok.verification.v1` (`VerificationServiceClient`, `VerificationServiceServer`, `VerifyRequest`, `VerifyResponse`, `ReadinessRequest`, `ReadinessResponse`).

## Wire Protocol & Framing
- Protobuf schema `proto/rustok/verification/v1/verification.proto`:
  - `Verify(VerifyRequest) returns (VerifyResponse)`
  - `GetReadiness(ReadinessRequest) returns (ReadinessResponse)`
  - Separate `ArtifactPullService.Fetch(ArtifactPullRequest) returns (stream ArtifactPullFrame)` on the pull-worker listener.
- The request body contains canonical UTF-8 JSON serialization of `TrustVerificationRequest`.
- The response body contains canonical UTF-8 JSON serialization of `TrustVerificationDecision`.
- Strict mTLS: The only production connection constructor requires `ClientTlsConfig` (`connect_with_tls`), ensuring bidirectional identity authentication.
- Bounded admission: The server enforces process-wide concurrent request ceilings via `WorkerAdmission::acquire()`.
- Bounded client transport: connection 10 seconds, readiness 5 seconds, verification 120 seconds; local timeout plus gRPC request deadline. Readiness is not serialized behind Verify.

## Minimum Contract Set

### Input DTOs/Commands
- `VerifyRequest`: Protobuf wrapper containing `trust_verification_request_json: bytes`.
- `ReadinessRequest`: Empty request triggering validation readiness verification.

### Domain Invariants
- **Fail-Closed Verification**: Transport network or deserialization failures never fall back to local admission; any RPC error results in `TrustVerificationError::Unavailable` or `TrustVerificationError::InvalidRequest`.
- **Readiness Invariant**: Readiness probe returns `ready = true` only when the worker process has loaded TLS materials, validated policies, and started listening.
- **Payload Framing**: JSON serialization preserves all typed fields of `TrustVerificationRequest` and `TrustVerificationDecision` without silent defaulting.

### Events / Outbox Side Effects
- The transport layer does not emit events or modify database state.

### Errors / Failure Codes
- `Status::invalid_argument`: Deserialization failure of `TrustVerificationRequest` from request payload.
- `Status::failed_precondition`: Explicit inner verifier rejection, mapped to `InvalidRequest`.
- `Status::unavailable`: Verifier or infrastructure unavailable, mapped to `Unavailable`. The transport does not forward internal diagnostics.
- `Status::resource_exhausted`: Worker admission concurrency or timeout reached.
- `Status::internal`: Serialization failure of `TrustVerificationDecision` to response payload.

## Verification & Test Coverage
- Unit tests verify readiness probe, successful verification pass-through, precondition rejection handling and bounded stalled RPCs through an actual loopback gRPC listener.
- Contract tests verify Cargo manifest standards, API documentation completeness, and Debug formatting.
