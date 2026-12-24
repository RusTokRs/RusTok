# rustok-verification-worker

## Purpose

Runs artifact trust verification outside the server and module runtime.

## Responsibilities

- enforce mounted signer and policy-revision constraints;
- host Cosign, SLSA, and CycloneDX verification adapters;
- return only typed redacted decisions with independent signature, provenance,
  SBOM, license-policy, and vulnerability-policy outcomes to `rustok-modules`.

## Interactions

`rustok-modules` owns the `TrustVerifier` port and admission decision. The
worker exposes `VerificationGrpcService` through the typed tonic transport;
host deployment supplies the listener and worker credentials. The worker does
not own CAS, database state, outbox writes, or artifact execution.

Verification RPCs use the shared process-wide bounded admission policy while
readiness remains available during saturation. SIGTERM/Ctrl+C initiates tonic
graceful shutdown. The pinned Cosign executable is rehashed before launch.
The shared Linux native child owner bounds raw evidence output and keeps the
original process group through exit observation and final reap; cancellation
requests forced cleanup. One monotonic deadline covers all signer/root
alternatives, signature and attestation commands. Retiring roots must be
live at result admission, even when their signer identity overlaps the
active root.

## Known Limitations / Pending Implementation

Trusted verification command execution requires Linux. The deployment must
provide an absolute Cosign executable and its SHA-256 digest, plus protected
worker-local provider/registry credentials and trust environment. The
cooperative Linux process-group check is not whole-tree sandboxing: escaped
descendants, host loss and external registry/KMS effects remain separate
proofs. The verifier uses the image/worker-owned registry/provider
environment; this is not the separate publication broker lease or private
signing-cache contract. End-to-end registry/Sigstore/KMS deployment evidence
and stronger OS containment remain outstanding.

## Entry points

- `src/lib.rs` — worker policy and verification boundary;
- `src/main.rs` — isolated process entrypoint.

## Documentation

See [local documentation](./docs/README.md).
