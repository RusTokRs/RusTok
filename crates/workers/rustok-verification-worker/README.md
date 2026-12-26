# rustok-verification-worker

## Purpose

Runs artifact trust verification outside the server and module runtime.

## Responsibilities

- route by exact OCI registry/repository before enforcing mounted signer,
  policy-revision and evidence constraints;
- host Cosign, SLSA, and CycloneDX verification adapters;
- isolate explicitly approved private first-party key trust to exact registry
  repositories, without weakening ordinary Marketplace transparency trust;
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
active root. The child receives only explicitly selected deployment inputs
plus a private 0700 home/TUF generation per repository policy. Cache admission uses the same
deadline; uncertain or failed commands abandon the old generation.

## Known Limitations / Pending Implementation

Trusted verification command execution requires Linux. The deployment must
provide an absolute Cosign executable and its SHA-256 digest, plus protected
worker-local read-only provider/registry credentials explicitly selected
through the [deployment contract](./docs/README.md#cosign-child-environment-and-trust-material).
The cooperative Linux process-group check is not whole-tree sandboxing:
escaped descendants, host loss, mounted provider files, metadata identity
and external registry/KMS effects remain separate proofs. The verifier does
not have a publication broker lease or signing authority. Cold-cache
Sigstore initialization, air-gapped bootstrap, real registry/KMS deployments
and stronger OS containment remain outstanding. One process shares its
selected deployment credential environment across routes; separate deployments
are required for independent OS/provider credential authority.

## Entry points

- `src/lib.rs` — worker policy and verification boundary;
- `src/main.rs` — isolated process entrypoint.

## Documentation

See the [public API contract](./CRATE_API.md), [developer guide](./docs/README.md), and [verification instructions](./docs/README.md#verification).
